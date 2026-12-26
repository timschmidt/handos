//! The pages around the games, and what is the same in all of them.

use hand_apps::Id;
use hand_apps::scenes::Stage;
use hand_apps::services::{Games as _, Tasks as _};
use hand_games::shelf::Game;
use hand_games::{Session, blocks, salvo};
use hand_ui::{Key, Point, Switch};

fn letter(s: &mut Stage, c: u8) {
    s.switch(Switch::Letter(c));
}

/// As the device does it: a picture only when one is asked for. Returns how
/// many that were.
fn run(s: &mut Stage, ms: u64) -> usize {
    let mut n = 0;
    for _ in 0..ms / 10 {
        s.now += 10;
        s.shell.tick(&mut s.sys, s.now);
        if s.shell.take_dirty() {
            s.frame();
            n += 1;
        }
    }
    n
}

fn steps(s: &Stage) -> u32 {
    match &s.sys.games().session {
        Session::Blocks(g) => g.steps(),
        Session::Bricks(g) => g.steps(),
        _ => 0,
    }
}

fn moves(s: &Stage) -> u32 {
    match &s.sys.games().session {
        Session::Tiles(g) => g.moves(),
        Session::Solitaire(g) => g.moves(),
        _ => 0,
    }
}

#[test]
fn what_lies_over_a_game_stops_it() {
    type Cover = fn(&mut Stage);
    let covers: [(&str, Cover); 4] = [
        ("menu", |s| s.keys(&[Key::Menu])),
        ("quick panel", |s| s.keys(&[Key::QuickPanel])),
        ("symbols", |s| {
            s.switch(Switch::Sym);
            s.switch(Switch::Sym);
        }),
        ("a question", |s| {
            s.keys(&[Key::Menu, Key::Char('n')]);
        }),
    ];
    for game in [Game::Blocks, Game::Bricks] {
        for (what, cover) in covers {
            let mut s = Stage::new();
            s.open(Id::Game, game as u32);
            s.switch(Switch::Enter);
            run(&mut s, 500);
            s.switch(Switch::Space);
            run(&mut s, 3000);
            assert!(steps(&s) > 150, "{game:?} {}", steps(&s));
            cover(&mut s);
            run(&mut s, 100);
            let at = steps(&s);
            assert!(!s.shell.moves(), "{what}: short refreshes again");
            let pictures = run(&mut s, 5000);
            assert_eq!(steps(&s), at, "{game:?} under {what}");
            assert!(pictures < 5, "{what}: {pictures} pictures of nothing");
        }
    }
}

/// A key that is down when a sheet comes is not seen going up.
#[test]
fn a_key_held_under_a_sheet_is_let_go() {
    let mut s = Stage::new();
    s.open(Id::Game, Game::Blocks as u32);
    s.switch(Switch::Enter);
    run(&mut s, 300);
    s.shell.switch(&mut s.sys, Switch::Letter(b'f'), true, s.now);
    run(&mut s, 50);
    s.keys(&[Key::Menu]);
    s.shell.switch(&mut s.sys, Switch::Letter(b'f'), false, s.now);
    run(&mut s, 200);
    s.keys(&[Key::Backspace]);
    s.keys(&[Key::Char('p')]);
    letter(&mut s, b's');
    letter(&mut s, b's');
    let x = |s: &Stage| match &s.sys.games().session {
        Session::Blocks(g) => g.active().unwrap().x,
        _ => 0,
    };
    let at = x(&s);
    run(&mut s, 600);
    assert_eq!(x(&s), at);
}

/// Eleven pictures a second while something moves, and none when nothing does.
#[test]
fn pictures_come_when_something_moves() {
    let mut s = Stage::new();
    s.open(Id::Game, Game::Bricks as u32);
    run(&mut s, 200);
    assert_eq!(run(&mut s, 5000), 0, "a ball that waits needs none");
    assert!(!s.shell.moves());
    s.switch(Switch::Enter);
    let n = run(&mut s, 1000);
    assert!((10..=12).contains(&n), "{n}");
    assert!(s.shell.moves());
    for quiet in [Game::Tiles, Game::Solitaire, Game::Salvo] {
        s.open(Id::Game, quiet as u32);
        run(&mut s, 1000);
        assert_eq!(run(&mut s, 5000), 0, "{quiet:?}");
        assert!(!s.shell.moves());
    }
}

/// Between two pictures of a ball so little changes that the panel can follow,
/// and the ball does not jump over its own width.
#[test]
fn little_changes_between_two_pictures() {
    let mut s = Stage::new();
    s.open(Id::Game, Game::Bricks as u32);
    s.switch(Switch::Enter);
    let ball = |s: &Stage| match &s.sys.games().session {
        Session::Bricks(g) => (g.balls()[0].px(), g.lives()),
        _ => panic!(),
    };
    let mut before = *s.frame();
    let mut at = ball(&s);
    let mut most = 0;
    for _ in 0..60 {
        s.now += 90;
        s.shell.tick(&mut s.sys, s.now);
        let now = *s.frame();
        let changed: u32 = before.iter().zip(&now).map(|(a, b)| (a ^ b).count_ones()).sum();
        most = most.max(changed);
        let next = ball(&s);
        if next.1 == at.1 {
            let (dx, dy) = (next.0.0 - at.0.0, next.0.1 - at.0.1);
            assert!(dx.abs().max(dy.abs()) <= 12, "{dx} {dy}");
        }
        (before, at) = (now, next);
    }
    println!("at most {most} pixels");
    assert!(most < 1200, "{most}");
}

#[test]
fn a_new_game_asks_only_if_there_is_something_to_lose() {
    let mut s = Stage::new();
    s.open(Id::Game, Game::Tiles as u32);
    letter(&mut s, b'n');
    s.keys(&[Key::Right, Key::Enter]);
    let points = |s: &Stage| matches!(&s.sys.games().session, Session::Tiles(g) if g.score() == 0);
    assert!(points(&s) && moves(&s) == 0);
    // Nobody has moved yet in this one.
    letter(&mut s, b'n');
    s.keys(&[Key::Left]);
    assert!(moves(&s) <= 1, "no question lies over it");
    for _ in 0..3 {
        for c in *b"sdfe" {
            letter(&mut s, c);
        }
    }
    let at = moves(&s);
    assert!(at > 3);
    letter(&mut s, b'n');
    s.keys(&[Key::Enter]);
    assert_eq!(moves(&s), at, "Cancel");
    letter(&mut s, b'n');
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(moves(&s), 0);
}

#[test]
fn rules_by_keys_and_by_touch() {
    let mut s = Stage::new();
    s.open(Id::Games, 0);
    // Blocks: the third.
    s.keys(&[Key::Down, Key::Down]);
    s.tap(35, 303);
    assert_eq!(s.shell.screen(), Id::GameRules);
    // The pop-up with 40 lines, by keys.
    s.keys(&[Key::Enter, Key::Down, Key::Enter]);
    assert_eq!(s.sys.games().rules(Game::Blocks)[0], 1);
    // First level, by touch: the row, then the last line above the bar.
    s.tap(120, 22 + 33 + 16);
    s.tap(200, 270);
    assert_eq!(s.sys.games().rules(Game::Blocks)[1], 4);
    s.keys(&[Key::Backspace]);
    assert_eq!(s.shell.screen(), Id::Games);
    s.keys(&[Key::Enter, Key::Enter]);
    match &s.sys.games().session {
        Session::Blocks(g) => assert_eq!((g.config().mode, g.level()), (blocks::Mode::Lines40, 11)),
        g => panic!("{g:?}"),
    }
    s.frame();
}

/// All rows and choices of all games: nothing is too wide, and every one can
/// be opened.
#[test]
fn every_rule_makes_a_game() {
    for game in Game::ALL {
        for (row, n) in game.choices().into_iter().enumerate() {
            for c in 0..n {
                let mut s = Stage::new();
                s.sys.games_mut().set_rule(game, row, c);
                s.open(Id::Game, game as u32);
                s.sys.games_mut().restart(5);
                s.settle();
                assert_eq!(s.sys.games().game(), Some(game));
                for k in [Switch::Enter, Switch::Letter(b's'), Switch::Letter(b'e'), Switch::Enter] {
                    s.switch(k);
                    run(&mut s, 200);
                }
            }
        }
    }
}

#[test]
fn scores_can_be_cleared() {
    let mut s = Stage::new();
    s.open(Id::GameScores, Game::Solitaire as u32);
    s.tap(30, 303);
    // No, then yes.
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.games().records(Game::Solitaire).count(), 3);
    s.tap(30, 303);
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(s.sys.games().records(Game::Solitaire).count(), 0);
    assert!(s.sys.games().records(Game::Blocks).count() > 0);
    s.frame();
    // The pop-up at the right leads to the other games.
    s.tap(200, 303);
    s.keys(&[Key::Down, Key::Enter]);
    s.frame();
}

/// Help turns its pages by keys, and leads to the other pages and back.
#[test]
fn help_has_a_page_for_each_game() {
    let mut s = Stage::new();
    s.open(Id::GameHelp, 0);
    let mut seen = vec![*s.frame()];
    for _ in 1..5 {
        s.keys(&[Key::PageDown]);
        assert!(!seen.contains(s.frame()));
        seen.push(*s.frame());
    }
    s.keys(&[Key::PageDown]);
    assert!(*s.frame() == seen[0]);
}

#[test]
fn a_hold_in_the_list_offers_the_pages_of_that_game() {
    let mut s = Stage::new();
    s.open(Id::Games, 0);
    s.hold(120, 22 + 3 * 52 + 20);
    s.keys(&[Key::Down, Key::Down, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::GameHelp);
    s.keys(&[Key::Backspace, Key::Char('s')]);
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.games().game()), (Id::Game, Some(Game::Salvo)), "the next one with S");
}

/// Solitaire by dragging, and a drop where nothing fits.
#[test]
fn cards_can_be_dragged() {
    let mut s = Stage::new();
    assert!(s.play("74b-solitaire"));
    s.keys(&[Key::Enter]);
    let before = moves(&s);
    // The queen, with the jack on it, fits nowhere; it comes back.
    s.swipe(Point::new(15, 78 + 20), Point::new(120, 200));
    assert_eq!(moves(&s), before);
    // The eight of diamonds goes onto no nine that is black, but the ten of
    // diamonds takes the nine of clubs with it.
    s.swipe(Point::new(50, 84), Point::new(150, 130));
    assert_eq!(moves(&s), before + 1);
    s.keys(&[Key::Char('u')]);
    assert_eq!(moves(&s), before);
}

/// The whole of Salvo: rounds, the shop, and the end.
#[test]
fn a_duel_to_its_end() {
    let mut s = Stage::new();
    s.sys.games_mut().set_rule(Game::Salvo, 0, 0);
    s.open(Id::Game, Game::Salvo as u32);
    let phase = |s: &Stage| match &s.sys.games().session {
        Session::Salvo(g) => g.phase(),
        _ => panic!(),
    };
    let mut shops = 0;
    for _ in 0..400 {
        match phase(&s) {
            salvo::Phase::Aim => {
                if let Session::Salvo(g) = &mut s.sys.games_mut().session {
                    g.set_health(1, 1);
                    let x = i32::from(g.tanks()[1].x);
                    g.explode_at(x, g.height(x).into(), 1);
                }
                s.switch(Switch::Enter);
            }
            salvo::Phase::Shop => {
                shops += 1;
                // Buys, goes up from the first row to the last: Done.
                s.switch(Switch::Enter);
                letter(&mut s, b'e');
                s.switch(Switch::Enter);
            }
            salvo::Phase::RoundOver => s.switch(Switch::Enter),
            salvo::Phase::Over => break,
            _ => _ = run(&mut s, 500),
        }
    }
    assert_eq!(phase(&s), salvo::Phase::Over, "the last key did not begin another game");
    assert!(shops >= 1);
    assert!(s.sys.games().finish().is_some(), "it is counted");
    assert_eq!(s.sys.games().records(Game::Salvo).next().unwrap().played, 1);
    // Enter begins the next one, but not the Enter that is still for this one.
    s.switch(Switch::Enter);
    assert!(s.sys.games().finish().is_some());
    run(&mut s, 700);
    s.switch(Switch::Enter);
    assert!(s.sys.games().finish().is_none());
}

/// What was deleted just before comes back with the shell's own key. U takes
/// back a move, whatever the toast says.
#[test]
fn a_game_keeps_its_own_undo() {
    let mut s = Stage::new();
    assert!(s.play("74b-solitaire"));
    s.keys(&[Key::Enter]);
    s.swipe(Point::new(50, 84), Point::new(150, 130));
    let (moved, id, arg) = (moves(&s), s.shell.screen(), Game::Solitaire as u32);
    let task = s.sys.task_row(0).unwrap().id;
    let all = s.sys.tasks();
    s.open(Id::TaskEdit, task);
    s.keys(&[Key::Command('T'), Key::Right, Key::Enter]);
    assert_eq!(s.sys.tasks(), all - 1);
    s.open(id, arg);
    s.keys(&[Key::Char('u')]);
    assert_eq!((moves(&s), s.sys.tasks()), (moved - 1, all - 1));
    s.keys(&[Key::Command('Z')]);
    assert_eq!((moves(&s), s.sys.tasks()), (moved - 1, all));
}
