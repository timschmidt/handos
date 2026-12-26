//! The five games through the real services, by keys and by touch, with a
//! restart, a lock and an alarm in the middle.

use hand_apps::Id;
use hand_apps::services::*;
use hand_games::shelf::{Game, Progress};
use hand_games::{Session, blocks, bricks, salvo, tiles};
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::script;
use hand_ui::{BAR_TOP, Key, Point, Switch};

fn boot(disk: &Disk) -> Sim<Real> {
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.started();
    s
}

fn letter(s: &mut Sim<Real>, c: u8) {
    s.stage.switch(Switch::Letter(c));
}

fn key(s: &mut Sim<Real>, k: Switch, down: bool) {
    s.stage.now += 15;
    s.stage.shell.switch(&mut s.stage.sys, k, down, s.stage.now);
}

/// Time on the device: the screen is drawn when it asks for it.
fn run(s: &mut Sim<Real>, ms: u64) {
    let end = s.stage.now + ms;
    while s.stage.now < end {
        s.stage.now += 10;
        s.stage.shell.tick(&mut s.stage.sys, s.stage.now);
        if s.stage.shell.take_dirty() {
            s.stage.frame();
        }
    }
    s.beat();
}

fn finger(s: &mut Sim<Real>, at: Option<(i32, i32)>) {
    s.stage.now += 15;
    let at = at.map(|(x, y)| Point::new(x, y));
    s.stage.shell.touch(&mut s.stage.sys, at.as_slice(), s.stage.now);
}

macro_rules! game {
    ($s:expr, $kind:ident) => {
        match &$s.stage.sys.games().session {
            Session::$kind(g) => g,
            other => panic!("{other:?}"),
        }
    };
}

/// Opens a game from the launcher, as its owner would.
fn by_keys(s: &mut Sim<Real>, game: Game) {
    s.stage.keys(&[Key::Home]);
    s.stage.settle();
    letter(s, b'g');
    letter(s, b'a');
    s.stage.switch(Switch::Enter);
    assert_eq!(s.stage.shell.screen(), Id::Games);
    s.stage.keys(&[Key::Down].repeat(game as usize));
    s.stage.switch(Switch::Enter);
    s.stage.settle();
    assert_eq!((s.stage.shell.screen(), s.stage.sys.games().game()), (Id::Game, Some(game)));
}

fn by_touch(s: &mut Sim<Real>, game: Game) {
    s.stage.open(Id::Games, 0);
    s.stage.tap(120, 22 + 26 + 52 * game as i32);
    assert_eq!((s.stage.shell.screen(), s.stage.sys.games().game()), (Id::Game, Some(game)));
}

/// Slides the way that gives most, so that it goes on for a while.
fn direction(g: &tiles::Tiles) -> tiles::Dir {
    let can = |d: &tiles::Dir| g.can_slide(*d);
    [tiles::Dir::Left, tiles::Dir::Down, tiles::Dir::Right, tiles::Dir::Up].into_iter().find(can).unwrap()
}

#[test]
fn all_five_by_keys_and_after_a_restart() {
    let disk = Disk::new();
    let mut s = boot(&disk);

    by_keys(&mut s, Game::Tiles);
    for _ in 0..40 {
        let c = match direction(game!(s, Tiles)) {
            tiles::Dir::Left => b's',
            tiles::Dir::Down => b'd',
            tiles::Dir::Right => b'f',
            tiles::Dir::Up => b'e',
        };
        letter(&mut s, c);
    }
    assert_eq!(game!(s, Tiles).moves(), 40);
    letter(&mut s, b'u');
    assert_eq!(game!(s, Tiles).moves(), 39);

    by_keys(&mut s, Game::Solitaire);
    for _ in 0..5 {
        s.stage.switch(Switch::Space);
    }
    assert_eq!(game!(s, Solitaire).board().len(1), 5);
    letter(&mut s, b'u');
    // Pick up and put down again.
    letter(&mut s, b'f');
    s.stage.switch(Switch::Enter);
    assert!(game!(s, Solitaire).held().is_some());
    s.stage.switch(Switch::Enter);
    assert!(game!(s, Solitaire).held().is_none());
    assert_eq!(game!(s, Solitaire).moves(), 4);

    by_keys(&mut s, Game::Blocks);
    run(&mut s, 3000);
    assert_eq!(game!(s, Blocks).steps(), 0, "it waits for its player");
    s.stage.switch(Switch::Enter);
    run(&mut s, 200);
    let x = game!(s, Blocks).active().unwrap().x;
    letter(&mut s, b's');
    assert_eq!(game!(s, Blocks).active().unwrap().x, x - 1);
    // Held, it goes to the wall by itself; let go, it stays.
    key(&mut s, Switch::Letter(b'f'), true);
    run(&mut s, 1200);
    key(&mut s, Switch::Letter(b'f'), false);
    let at = game!(s, Blocks).active().unwrap().cells();
    assert_eq!(at.iter().map(|c| c.0).max(), Some(blocks::W as i8 - 1));
    s.stage.switch(Switch::Space);
    assert_eq!(game!(s, Blocks).pieces(), 1);
    run(&mut s, 400);
    letter(&mut s, b'w');
    assert!(game!(s, Blocks).held_piece().is_some());
    letter(&mut s, b'p');
    let steps = game!(s, Blocks).steps();
    run(&mut s, 2000);
    assert_eq!(game!(s, Blocks).steps(), steps, "paused");

    by_keys(&mut s, Game::Bricks);
    let (x, _) = game!(s, Bricks).paddle();
    key(&mut s, Switch::Letter(b's'), true);
    run(&mut s, 300);
    key(&mut s, Switch::Letter(b's'), false);
    assert!(game!(s, Bricks).paddle().0 < x - 10 * bricks::ONE);
    s.stage.switch(Switch::Enter);
    run(&mut s, 6000);
    assert!(game!(s, Bricks).score() > 0);

    by_keys(&mut s, Game::Salvo);
    let angle = game!(s, Salvo).tanks()[0].angle;
    letter(&mut s, b'e');
    assert_eq!(game!(s, Salvo).tanks()[0].angle, angle + 1);
    key(&mut s, Switch::Letter(b'e'), true);
    run(&mut s, 1000);
    key(&mut s, Switch::Letter(b'e'), false);
    let turned = game!(s, Salvo).tanks()[0].angle;
    assert!(turned > angle + 10, "{turned}");
    run(&mut s, 1000);
    assert_eq!(game!(s, Salvo).tanks()[0].angle, turned);
    // The list of weapons: the second one.
    letter(&mut s, b'w');
    s.stage.switch(Switch::Letter(b'd'));
    s.stage.switch(Switch::Enter);
    assert_eq!(game!(s, Salvo).tanks()[0].weapon, 1);
    s.stage.switch(Switch::Enter);
    assert_eq!(game!(s, Salvo).phase(), salvo::Phase::Flight);
    // The other one shoots, and it is our turn again or the round is over.
    for _ in 0..600 {
        run(&mut s, 100);
        if matches!(game!(s, Salvo).phase(), salvo::Phase::Aim | salvo::Phase::RoundOver) {
            break;
        }
    }
    assert!(matches!(game!(s, Salvo).phase(), salvo::Phase::Aim | salvo::Phase::RoundOver));

    // Left, and a moment later without power.
    s.stage.keys(&[Key::Home]);
    let before = Game::ALL.map(|g| s.stage.sys.games().progress(g));
    assert!(before.iter().all(Option::is_some), "{before:?}");
    s.wait(12_000);
    s.wait(1000);
    drop(s);
    let mut s = boot(&disk);
    assert_eq!(Game::ALL.map(|g| s.stage.sys.games().progress(g)), before);
    by_keys(&mut s, Game::Tiles);
    assert_eq!(game!(s, Tiles).moves(), 39);
    by_keys(&mut s, Game::Blocks);
    assert_eq!(game!(s, Blocks).steps(), steps);
    run(&mut s, 1000);
    assert_eq!(game!(s, Blocks).steps(), steps, "it waits to be gone on with");
    letter(&mut s, b'p');
    run(&mut s, 1000);
    assert!(game!(s, Blocks).steps() > steps + 30);
}

#[test]
fn all_five_by_touch() {
    let disk = Disk::new();
    let mut s = boot(&disk);

    by_touch(&mut s, Game::Tiles);
    for _ in 0..12 {
        let (dx, dy) = match direction(game!(s, Tiles)) {
            tiles::Dir::Left => (-60, 0),
            tiles::Dir::Down => (0, 60),
            tiles::Dir::Right => (60, 0),
            tiles::Dir::Up => (0, -60),
        };
        s.stage.swipe(Point::new(120, 160), Point::new(120 + dx, 160 + dy));
    }
    assert_eq!(game!(s, Tiles).moves(), 12);
    s.stage.tap(75, 303);
    assert_eq!(game!(s, Tiles).moves(), 11, "Undo");
    // The arrow in the title goes back to the list.
    s.stage.tap(8, 10);
    assert_eq!(s.stage.shell.screen(), Id::Games);

    by_touch(&mut s, Game::Solitaire);
    let stock = game!(s, Solitaire).board().len(0);
    s.stage.tap(16, 40);
    // The card lies open now; an ace has gone up by itself.
    assert_eq!(game!(s, Solitaire).board().len(0), stock - 1);
    // A card that is tapped goes where it fits, or stays: try all of them.
    for x in 0..7 {
        let (g, up) = (game!(s, Solitaire), 6 + x);
        let y = 74 + 5 * g.board().down(up) as i32 + 20;
        s.stage.tap(17 + 34 * i32::from(x), y);
    }
    let g = game!(s, Solitaire);
    assert!(g.board().valid() && g.moves() >= 1);

    by_touch(&mut s, Game::Blocks);
    s.stage.tap(70, 200);
    run(&mut s, 200);
    let a = game!(s, Blocks).active().unwrap();
    s.stage.tap(70, 200);
    let b = game!(s, Blocks).active().unwrap();
    assert!(a.piece == blocks::Piece::O || a.rot != b.rot);
    // Slowly three columns to the right, under the finger.
    for i in 0..=8 {
        finger(&mut s, Some((60 + 5 * i, 200)));
    }
    assert_eq!(game!(s, Blocks).active().unwrap().x, b.x + 3);
    for _ in 0..30 {
        finger(&mut s, Some((100, 200)));
    }
    finger(&mut s, None);
    let pieces = game!(s, Blocks).pieces();
    s.stage.swipe(Point::new(80, 100), Point::new(80, 200));
    assert_eq!(game!(s, Blocks).pieces(), pieces + 1, "a flick down drops");
    run(&mut s, 400);
    s.stage.swipe(Point::new(80, 200), Point::new(80, 100));
    assert!(game!(s, Blocks).held_piece().is_some(), "a flick up holds");

    by_touch(&mut s, Game::Bricks);
    s.stage.tap(120, 200);
    assert_eq!(game!(s, Bricks).phase(), bricks::Phase::Play);
    let lives = game!(s, Bricks).lives();
    // The paddle stays under the ball because the finger does.
    for _ in 0..2500 {
        let x = i32::from(game!(s, Bricks).balls()[0].px().0) + 8;
        finger(&mut s, Some((x, 260)));
        run(&mut s, 10);
    }
    let g = game!(s, Bricks);
    assert!(g.score() > 50 && g.lives() == lives, "{} points, {} lives", g.score(), g.lives());
    finger(&mut s, None);

    by_touch(&mut s, Game::Salvo);
    // The barrel points to the finger, and the farther that is the stronger.
    let t = game!(s, Salvo).tanks()[0];
    let (x, y) = (i32::from(t.x), BAR_TOP - i32::from(t.y_px()));
    finger(&mut s, Some((x + 20, y - 30)));
    finger(&mut s, Some((x + 40, y - 50)));
    finger(&mut s, None);
    let t = game!(s, Salvo).tanks()[0];
    assert!((40..55).contains(&t.angle) && (400..600).contains(&t.power), "{} {}", t.angle, t.power);
    // The pop-up with the weapons, the third of them, and Fire.
    s.stage.tap(215, 303);
    assert!(game!(s, Salvo).menu().is_some());
    s.stage.tap(100, 22 + 33 + 2 * 33 + 16);
    assert_eq!(game!(s, Salvo).tanks()[0].weapon, 2);
    s.stage.tap(25, 303);
    assert_eq!(game!(s, Salvo).tanks()[0].last_weapon, 2);
}

/// Locks, unlocks, and finds the game as it was.
#[test]
fn a_lock_in_the_middle_stops_it() {
    let mut s = boot(&Disk::new());
    by_keys(&mut s, Game::Blocks);
    s.stage.switch(Switch::Enter);
    run(&mut s, 2000);
    // With a key held down.
    key(&mut s, Switch::Letter(b'd'), true);
    run(&mut s, 200);
    let rows = game!(s, Blocks).active().unwrap().y;
    s.stage.switch(Switch::Side);
    assert_eq!(s.stage.shell.screen(), Id::Lock);
    key(&mut s, Switch::Letter(b'd'), false);
    let steps = game!(s, Blocks).steps();
    run(&mut s, 20_000);
    assert_eq!(game!(s, Blocks).steps(), steps);
    play_on(&mut s, "press space; wait 1000");
    assert_eq!(s.stage.shell.screen(), Id::Game);
    run(&mut s, 3000);
    assert_eq!(game!(s, Blocks).steps(), steps, "it waits until somebody goes on");
    s.stage.switch(Switch::Enter);
    run(&mut s, 200);
    let g = game!(s, Blocks);
    assert!(g.steps() > steps && g.active().unwrap().y <= rows + 1, "the key is not held any more");
}

/// A script that does not begin at the launcher.
fn play_on(s: &mut Sim<Real>, script: &str) {
    for line in script.split(';') {
        let (word, rest) = line.trim().split_once(' ').unwrap();
        match word {
            "press" => s.stage.switch(script::switch(rest).unwrap()),
            _ => s.wait(rest.parse().unwrap()),
        }
        s.beat();
    }
}

#[test]
fn an_alarm_over_a_game() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let now = s.stage.sys.now();
    let minute = now.moment().minute + 2;
    s.stage.sys.set_wake(0, &Wake { minute, on: true, ..Wake::default() });
    by_keys(&mut s, Game::Bricks);
    s.stage.switch(Switch::Enter);
    for _ in 0..200 {
        // It must not end by itself meanwhile.
        let x = i32::from(game!(s, Bricks).balls()[0].px().0) + 8;
        finger(&mut s, Some((x, 260)));
        run(&mut s, 30);
    }
    finger(&mut s, None);
    let score = game!(s, Bricks).score();
    assert!(score > 0);
    s.forward(3);
    s.wait(200);
    assert_eq!(s.stage.shell.screen(), Id::Alarm);
    let steps = game!(s, Bricks).steps();
    run(&mut s, 5000);
    assert_eq!(game!(s, Bricks).steps(), steps, "nobody can play behind an alarm");
    // It is also safe there: the power may go while it rings.
    s.wait(1000);
    let after = boot(&disk);
    assert_eq!(after.stage.sys.games().progress(Game::Bricks), Some(Progress::Points(score)));
    drop(after);
    s.stage.keys(&[Key::Enter]);
    s.wait(500);
    assert_eq!(s.stage.shell.screen(), Id::Game);
    run(&mut s, 2000);
    assert_eq!(game!(s, Bricks).steps(), steps);
    letter(&mut s, b'p');
    run(&mut s, 500);
    assert!(game!(s, Bricks).steps() > steps);
}

/// What the flash gets in 20 minutes of 4096, played without thinking, so that
/// games end after a minute or a few. One game that lasts longer writes less:
/// see the tests of `hand_games::shelf`.
#[test]
fn the_flash_wears_slowly() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    by_keys(&mut s, Game::Tiles);
    let play = |s: &mut Sim<Real>, a_second: usize, leave: usize| {
        let (written, steps) = (s.stage.sys.games.written, disk.games.steps());
        let mut games = 1;
        for second in 0..1200 {
            if s.stage.sys.games().session.over() {
                by_keys(s, Game::Tiles);
                letter(s, b'n');
                games += 1;
            }
            for i in 0..a_second {
                letter(s, b"sdfe"[(second + i) % 4]);
            }
            if second % leave == leave - 1 {
                by_keys(s, Game::Tiles);
            }
            s.wait(1000 - 80 * a_second as u64);
        }
        let written = s.stage.sys.games.written - written;
        println!(
            "{a_second} moves a second, left after {leave}: {games} games, {written} records, {} steps",
            disk.games.steps() - steps
        );
        written
    };
    assert!((5..=20).contains(&play(&mut s, 1, 3600)));
    assert!((20..=45).contains(&play(&mut s, 4, 3600)));
    assert!(play(&mut s, 1, 120) <= 30);
    // Somebody who leaves it all the time: one round of writing in 10 s.
    assert!(play(&mut s, 1, 2) <= 3 * 120);
}

/// The power goes at each step of a write: there is always the game before or
/// the game after.
#[test]
fn a_power_cut_leaves_one_of_two_games() {
    for cut in 0..40 {
        let disk = Disk::new();
        let mut s = boot(&disk);
        by_keys(&mut s, Game::Solitaire);
        s.stage.switch(Switch::Space);
        s.stage.keys(&[Key::Home]);
        s.wait(12_000);
        by_keys(&mut s, Game::Solitaire);
        s.stage.switch(Switch::Space);
        s.stage.keys(&[Key::Home]);
        disk.games.cut_after(Some(cut));
        s.wait(12_000);
        drop(s);
        disk.games.cut_after(None);
        let mut s = boot(&disk);
        by_keys(&mut s, Game::Solitaire);
        let moves = game!(s, Solitaire).moves();
        assert!((1..=2).contains(&moves), "{cut}: {moves}");
    }
}
