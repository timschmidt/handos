//! Every page can be left, with a finger alone and with keys alone, wherever
//! it was opened from.

use hand_apps::Id;
use hand_apps::scenes::Stage;
use hand_ui::{Key, Point, Switch};

/// What is open: a page, and a sheet over it.
type Place = (Id, Option<Id>);

fn place(s: &Stage) -> Place {
    (s.shell.screen(), s.shell.sheet())
}

/// A stage with `id` opened from the launcher. `None` for what does not stay
/// open like this, such as a question that nobody asks.
fn stage(id: Id) -> Option<(Stage, Place)> {
    let mut s = Stage::new();
    s.sys.vault.open = [true; 3];
    s.open(id, 0);
    let at = place(&s);
    (at.0 == id || at.1 == Some(id)).then_some((s, at))
}

/// The start, the lock and the first questions end by what they ask for.
fn is_apart(id: Id) -> bool {
    matches!(id, Id::Boot | Id::Lock | Id::Setup | Id::Launcher)
}

/// Another page, or the sheet is gone. A sheet more is no way out.
fn is_left(s: &Stage, at: Place) -> bool {
    s.shell.screen() != at.0 || (at.1.is_some() && s.shell.sheet().is_none())
}

fn by_finger(s: &mut Stage, at: Place) -> bool {
    // The arrow.
    s.tap(10, 10);
    if is_left(s, at) {
        return true;
    }
    // The name held, and a tap on "Home", which is the last row. A tap below
    // it only closes the list.
    for y in (42..310).step_by(40).rev() {
        s.hold(20, 10);
        if s.shell.sheet() != Some(Id::Switcher) {
            // The tap on the name had opened its menu; another closes it.
            s.tap(10, 10);
            continue;
        }
        s.tap(120, y);
        if s.shell.screen() == Id::Launcher {
            return true;
        }
    }
    // A sheet or a page without a title: something on it does it.
    for y in (40..320).step_by(14) {
        for x in (16..240).step_by(26) {
            s.tap(x, y);
            if is_left(s, at) {
                return true;
            }
        }
    }
    false
}

/// `⌫` as the keyboard has it: held, it goes Home, but in a text it deletes.
fn hold_back(s: &mut Stage, ms: u64) {
    for (down, ms) in [(true, ms), (false, 1000)] {
        s.shell.switch(&mut s.sys, Switch::Backspace, down, s.now);
        for _ in 0..ms / 40 {
            s.now += 40;
            s.shell.tick(&mut s.sys, s.now);
            s.frame();
        }
    }
}

fn by_keys(s: &mut Stage, at: Place) -> bool {
    // Out of a text first, down to the bar.
    for downs in [0, 1, 2, 6, 24] {
        s.keys(&[Key::Down; 24][..downs]);
        hold_back(s, 80);
        if is_left(s, at) {
            return true;
        }
    }
    // Or until the text is empty, and once more.
    hold_back(s, 6000);
    hold_back(s, 80);
    if is_left(s, at) {
        return true;
    }
    // In a terminal all keys but `sym` belong to the other computer.
    s.keys(&[Key::Command('H')]);
    is_left(s, at)
}

#[test]
fn every_page_has_a_way_out() {
    let mut stuck = Vec::new();
    let mut seen = 0;
    for &id in Id::ALL.iter().filter(|i| !is_apart(**i)) {
        for (way, leave) in [("finger", by_finger as fn(&mut Stage, Place) -> bool), ("keys", by_keys)] {
            let Some((mut s, at)) = stage(id) else { continue };
            seen += 1;
            if !leave(&mut s, at) {
                stuck.push((id, way));
            }
        }
    }
    assert!(seen > 120, "{seen}");
    assert_eq!(stuck, []);
}

/// Without the time that movements take.
fn go(s: &mut Stage, id: Id) -> bool {
    s.shell.go(&mut s.sys, id, 0, s.now);
    for _ in 0..2 {
        s.now += 400;
        s.shell.tick(&mut s.sys, s.now);
        s.frame();
    }
    s.shell.sheet().is_none() && s.shell.screen() == id
}

#[test]
fn whatever_opened_a_page_gets_it_back() {
    let mut stuck = Vec::new();
    let mut seen = 0;
    // The pages for the PIN fill the screen and have a button for it; from an
    // alarm and a crash the way leads Home. The others go back by themselves
    // where there is nothing to show.
    let apart = |id: Id| {
        let empty = [Id::InCall, Id::Track, Id::AppPage, Id::Received, Id::RuneApp, Id::VpnOpened];
        let letter = matches!(id, Id::Letter | Id::LetterPicture);
        is_apart(id) || letter || matches!(id, Id::Pin | Id::Recover | Id::Alarm | Id::Crash) || empty.contains(&id)
    };
    for &from in Id::ALL.iter().filter(|i| !apart(**i)) {
        let Some((mut s, (_, None))) = stage(from) else { continue };
        for &id in Id::ALL.iter().filter(|i| **i != from && !apart(**i)) {
            if !go(&mut s, id) {
                if s.shell.sheet().is_some() {
                    s.keys(&[Key::Home]);
                }
            } else {
                seen += 1;
                for fingers in [&[Point::new(10, 10)][..], &[]] {
                    s.now += 40;
                    s.shell.touch(&mut s.sys, fingers, s.now);
                }
                if s.shell.screen() != from {
                    stuck.push((from, id, s.shell.screen()));
                }
            }
            if s.shell.screen() != from || s.shell.sheet().is_some() {
                s = stage(from).unwrap().0;
            }
        }
    }
    assert!(seen > 3000, "{seen}");
    assert_eq!(stuck, []);
}

#[test]
fn find_is_left_as_it_was_entered() {
    let mut s = Stage::new();
    s.open(Id::Find, 0);
    s.type_text("harb");
    s.keys(&[Key::Enter]);
    s.settle();
    let hit = s.shell.screen();
    assert_ne!(hit, Id::Find);
    s.tap(10, 10);
    s.settle();
    assert_eq!(s.shell.screen(), Id::Find, "from {hit:?}");
    // Nothing typed since: back, and not a letter less.
    s.keys(&[Key::Backspace]);
    assert_eq!(s.shell.screen(), Id::Launcher);
    // With a letter more, `⌫` deletes as in any text.
    s.open(Id::Find, 0);
    s.type_text("harb");
    s.keys(&[Key::Enter]);
    s.settle();
    s.tap(10, 10);
    s.settle();
    s.type_text("o");
    s.keys(&[Key::Backspace, Key::Backspace]);
    assert_eq!(s.shell.screen(), Id::Find);
    // From the launcher there is no arrow, but the last row of the last apps.
    s.open(Id::Find, 0);
    let at = place(&s);
    assert!(by_finger(&mut s, at));
    assert_eq!(s.shell.screen(), Id::Launcher);
}
