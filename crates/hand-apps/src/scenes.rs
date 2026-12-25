//! The packet's screens as states of a running shell.
//!
//! Each scene is reached the way its owner would reach it, by keys and
//! touches, so drawing one also tests the way there. Used by the golden
//! tests, by `hand-sim --screen`, and to show screens on the panel.

use crate::fake::Fake;
use crate::screen::Notice;
use crate::{Id, Shell};
use hand_ui::{Key, Panel, Point, Switch, WORDS};

/// A shell, its system and a clock that the scene advances.
pub struct Stage {
    pub shell: Shell,
    pub sys: Fake,
    pub now: u64,
    frame: [u32; WORDS],
}

type Scene = fn(&mut Stage);

/// Every scene, by the name of its picture in `design/screens`.
pub static SCENES: [(&str, Scene); 21] = [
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
        s.quiet();
        s.open(Id::NoteEdit, 0);
        s.keys(&[Key::Menu, Key::Down, Key::Down, Key::Down, Key::Down]);
    }),
    ("06-dialog", |s| {
        s.sys.unread = 0;
        s.open(Id::Notes, 0);
        s.keys(&[Key::Command('X')]);
    }),
    ("07-find", |s| {
        s.sys.unread = 0;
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
        s.sys.unread = 0;
        s.open(Id::Settings, 0);
    }),
    ("10-radios", |s| {
        s.sys.unread = 0;
        s.home();
        s.open(Id::Settings, 0);
        s.tap(100, 40);
    }),
    ("12-battery", |s| {
        s.sys.unread = 0;
        s.open(Id::Settings, 0);
        s.tap(100, 170);
    }),
    ("13-usb", |s| {
        s.home();
        s.touch_mode();
        s.shell.notify(&mut s.sys, Notice::UsbConnected, s.now);
    }),
    ("15-night", |s| {
        s.sys.unread = 0;
        s.sys.flags[0] = true;
        s.open(Id::Settings, 0);
    }),
    ("16-notification", |s| {
        s.sys.unread = 0;
        s.open(Id::Calendar, 0);
        let (from, text) = ("Ridge group".into(), "Sam: at the hut, 2 °C and clear".into());
        s.shell.notify(&mut s.sys, Notice::Message { from, text, chat: 0 }, s.now);
    }),
    ("17-wifi", |s| {
        s.sys.unread = 0;
        s.open(Id::Wifi, 0);
        s.tap(80, 205);
        s.type_text("cold-boots-7");
    }),
    ("18-alarm", |s| {
        s.home();
        (s.sys.alarm.day, s.sys.alarm.weekday) = (26, 5);
        s.shell.notify(&mut s.sys, Notice::Alarm, s.now);
    }),
    ("19-no-card", |s| {
        s.sys.unread = 0;
        (s.sys.gps, s.sys.wifi) = (true, false);
        s.open(Id::Maps, 0);
    }),
    ("20-calendar-day", |s| {
        s.sys.unread = 0;
        s.open(Id::Calendar, 0);
    }),
    ("26-notes", |s| {
        s.sys.unread = 0;
        s.open(Id::Notes, 0);
    }),
    ("27-note-edit", |s| {
        s.quiet();
        s.open(Id::NoteEdit, 0);
    }),
    ("50-terminal", Stage::terminal),
];

impl Stage {
    #[must_use]
    pub fn new() -> Self {
        let mut sys = Fake::new();
        let shell = Shell::new(&mut sys, 0);
        let mut s = Self { shell, sys, now: 0, frame: [0; WORDS] };
        s.settle();
        s
    }

    /// Plays the scene `name`; false if there is none.
    pub fn play(&mut self, name: &str) -> bool {
        let Some((_, scene)) = SCENES.iter().find(|s| s.0 == name) else { return false };
        scene(self);
        self.settle();
        true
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

    /// A touch that does nothing but show that touch is in use.
    fn touch_mode(&mut self) {
        self.swipe(Point::new(100, 200), Point::new(106, 209));
    }

    /// Only what the device cannot switch off: the packet shows some screens
    /// with an empty status area.
    fn quiet(&mut self) {
        self.sys.unread = 0;
        (self.sys.wifi, self.sys.mesh) = (false, false);
    }

    fn terminal(&mut self) {
        self.sys.unread = 0;
        self.sys.mesh = false;
        self.open(Id::Terminal, 0);
    }
}

impl Default for Stage {
    fn default() -> Self {
        Self::new()
    }
}
