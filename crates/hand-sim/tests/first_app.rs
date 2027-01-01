//! The first app of somebody who has only the device: written from a
//! template, run, corrected after an error, put into the launcher, found,
//! opened after a restart, and removed. Once by keys alone and once by
//! fingers, where only text is typed. Without the engine these tests say so
//! and do nothing.

use hand_apps::Id;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::rune::built;
use hand_sim::script;
use std::path::PathBuf;

struct Writer {
    s: Box<Sim<Real>>,
    disk: Disk,
    engine: PathBuf,
}

impl Writer {
    fn new() -> Option<Self> {
        let engine = built().or_else(|| {
            eprintln!("skipped: target/rune/hand-rune is not built");
            None
        })?;
        let disk = Disk::new();
        Some(Self { s: on(&disk, &engine), disk, engine })
    }

    fn restart(&mut self) {
        // What was typed or changed last is stored a moment later.
        self.s.wait(3000);
        self.s = on(&self.disk, &self.engine);
    }

    #[track_caller]
    fn play(&mut self, text: &str) {
        for line in text.split(';') {
            script::run(&mut self.s, line, 1).unwrap();
            self.s.wait(150);
        }
    }

    #[track_caller]
    fn sees(&mut self, screen: Id, words: &str) {
        for _ in 0..200 {
            if self.s.stage.shell.screen() == screen && self.s.stage.says(words) {
                return;
            }
            self.s.wait(50);
        }
        let out = std::env::temp_dir().join("first-app.png");
        hand_sim::save_png(self.s.stage.frame(), 1, &out).unwrap();
        panic!("no {words:?} on {screen:?}: at {:?}, see {}", self.s.stage.shell.screen(), out.display());
    }
}

fn on(disk: &Disk, engine: &std::path::Path) -> Box<Sim<Real>> {
    let mut s = Box::new(Sim::new(start(disk.clone(), Vec::new()).unwrap()));
    s.use_rune(engine).unwrap();
    s.started();
    s.stage.home();
    s
}

#[test]
fn by_keys_alone() {
    let Some(mut w) = Writer::new() else { return };
    w.play("type ru; key enter");
    w.sees(Id::Projects, "No programs yet");
    w.play("press sym n; type Shopping; key enter");
    w.sees(Id::Code, "Shopping");

    // Another text, with a quote too few.
    w.play("press sym f; type None yet; key enter; press sym f; type Nothing to buy");
    w.play("press sym f; type == day; key enter; press sym f; type == dya");
    w.play("press sym r");
    w.sees(Id::Code, "No local variable \"dya\"");
    // The caret is at the mistake.
    w.play("press sym f; type dya; key enter; press sym f; type day");
    w.play("press sym r");
    w.sees(Id::RuneApp, "Nothing to buy. Press Add.");
    w.play("key enter; type Milk; key enter");
    w.sees(Id::RuneApp, "Milk");

    w.play("key back");
    w.sees(Id::Code, "Shopping");
    w.play("press sym p");
    w.sees(Id::AddApp, "Shopping");
    w.play("key enter");
    w.sees(Id::Code, "It is in the launcher");

    w.restart();
    w.play("press sym f; type shop");
    w.sees(Id::Find, "Shopping");
    w.play("key enter");
    w.sees(Id::RuneApp, "Milk");
    w.play("press sym i");
    w.sees(Id::AppPage, "In the launcher");
}

#[test]
fn by_fingers_alone() {
    let Some(mut w) = Writer::new() else { return };
    w.play("swipe 120 250 120 50; wait 800; tap 160 260");
    w.sees(Id::Projects, "No programs yet");
    w.play("tap 24 303; type Shopping; tap 32 303");
    w.sees(Id::Code, "Shopping");

    // The menu hangs at the title. A bracket too many, from the strip.
    w.play("tap 50 10; tap 50 110; type == day; tap 24 303; tap 218 303; type == dya; tap 218 303");
    w.sees(Id::Code, "No local variable \"dya\"");
    for _ in 0..4 {
        w.play("hold 100 100; tap 50 140");
    }
    w.play("tap 218 303");
    w.sees(Id::RuneApp, "None yet. Press Add.");
    w.play("tap 24 303; type Milk; tap 188 148");
    w.sees(Id::RuneApp, "Milk");
    w.play("tap 20 32; tap 5 10");
    w.sees(Id::Code, "Shopping");
    w.play("tap 50 10; tap 50 84");
    w.sees(Id::AddApp, "Shopping");
    w.play("tap 24 303");
    w.sees(Id::Code, "It is in the launcher");

    w.restart();
    w.play("swipe 120 250 120 50; wait 800; tap 210 260");
    w.sees(Id::RuneApp, "1 days");
}
