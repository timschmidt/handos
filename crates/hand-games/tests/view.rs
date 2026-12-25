//! Bricks and Salvo played through their screens, as the app does it: touches
//! and pictures at 30 fps.
//!
//! `HANDOS_SHEET=/some/folder cargo test -p hand-games --test view` also writes
//! the pictures there as PGM files, to look at them.

use hand_games::bricks::{self, Bricks};
use hand_games::salvo::{self, Kind, Phase, Salvo, Style, Weapon};
use hand_games::view::{self, Ask, Pad};
use hand_games::{Button, Input};
use hand_ui::{BAR_TOP, CONTENT, Gesture, Panel, Point, Status, Surface, Switch, Ui, UiState, WORDS};

const W: i32 = 240;
const H: i32 = 320;
type Picture = Box<[u32; WORDS]>;

fn white() -> Picture {
    Box::new([u32::MAX; WORDS])
}

fn black(p: &mut Picture, x: i32, y: i32) -> bool {
    Panel(p).read(x, y) >> 31 != 0
}

fn changed(a: &Picture, b: &Picture) -> u32 {
    a.iter().zip(b.iter()).map(|(a, b)| (a ^ b).count_ones()).sum()
}

fn sheet(name: &str, p: &mut Picture) {
    let Some(dir) = std::env::var_os("HANDOS_SHEET") else { return };
    let mut out = format!("P5 {W} {H} 255\n").into_bytes();
    for y in 0..H {
        out.extend((0..W).map(|x| if black(p, x, y) { 30 } else { 235 }));
    }
    std::fs::write(std::path::Path::new(&dir).join(format!("{name}.pgm")), out).unwrap();
}

/// A screen: what the app keeps for it.
struct Screen {
    st: UiState,
    status: Status,
    now: u64,
}

impl Screen {
    fn new() -> Self {
        let mut status = Status { percent: 80, ..Status::default() };
        status.clock.push_str("14:32");
        Self { st: UiState::default(), status, now: 10_000 }
    }

    fn event<R>(&mut self, i: impl Into<hand_ui::Input>, view: impl FnOnce(&mut Ui<'_>) -> R) -> R {
        let mut ui = Ui::event(&mut self.st, &self.status, i.into(), self.now);
        let r = view(&mut ui);
        ui.finish();
        r
    }

    fn picture<R>(&mut self, p: &mut Picture, title: &str, mut view: impl FnMut(&mut Ui<'_>) -> R) {
        let mut panel = Panel(p);
        let mut ui = Ui::draw(&mut self.st, &self.status, &mut panel, self.now);
        ui.title_back(title);
        view(&mut ui);
        ui.finish();
        self.now += 33;
    }
}

fn touch(g: Gesture) -> hand_ui::Input {
    hand_ui::Input::Touch(g)
}

fn drag(x: i32, y: i32) -> hand_ui::Input {
    let at = Point::new(x, y);
    touch(Gesture::Drag { from: at, at, dx: 0, dy: 0, held: false })
}

/// Nothing is drawn over the title, and the command bar's rule is whole.
fn inside(p: &mut Picture, title: &str, s: &mut Screen) {
    let mut only = white();
    s.picture(&mut only, title, |_| ());
    for y in 0..CONTENT.y {
        for x in 0..W {
            assert_eq!(black(p, x, y), black(&mut only, x, y), "title at {x}, {y}");
        }
    }
    assert!((0..W).all(|x| black(p, x, BAR_TOP)), "the bar's rule");
}

/// A whole level by finger alone. Between two pictures only what moves
/// changes, and the ball's pictures touch each other, also at full speed.
#[test]
fn bricks_by_touch() {
    let mut s = Screen::new();
    let mut g = Bricks::new(bricks::Config { lives: 9, speed: 2, ..bricks::Config::DEFAULT }, 12);
    let mut p = white();
    s.picture(&mut p, "Bricks", |ui| view::bricks(ui, &mut g, 0, false));
    inside(&mut p, "Bricks", &mut s);
    sheet("bricks-start", &mut p);

    let (mut most, mut sum, mut frames) = (0, 0, 0);
    let mut shown = false;
    while g.cleared() == 0 {
        frames += 1;
        assert!(frames < 30 * 600, "a level in ten minutes: {} bricks left", g.bricks_left());
        if frames % 40 == 0 && g.balls().iter().any(|b| b.live() && b.stuck()) {
            let at = Point::new(120, 200);
            s.event(touch(Gesture::Down(at)), |ui| view::bricks(ui, &mut g, 0, false));
            s.event(touch(Gesture::Tap(at)), |ui| view::bricks(ui, &mut g, 0, false));
        } else if let Some(b) = g.balls().iter().filter(|b| b.live()).max_by_key(|b| b.y) {
            // Meet it off the middle, or it goes up and down for ever.
            let x = i32::from(b.px().0) + (frames / 90 % 5 - 2) * 8;
            s.event(drag(x, 250), |ui| view::bricks(ui, &mut g, 0, false));
        }
        let old: Vec<_> = g.balls().to_vec();
        for _ in 0..2 {
            g.step();
            g.check().unwrap();
        }
        for (a, b) in old.iter().zip(g.balls()) {
            if a.live() && b.live() && !a.stuck() && !b.stuck() {
                let far = (i32::from(a.px().0) - i32::from(b.px().0)).abs();
                let high = (i32::from(a.px().1) - i32::from(b.px().1)).abs();
                assert!(far.max(high) <= bricks::BALL, "a gap in the ball's path: {far}, {high}");
            }
        }
        let before = p.clone();
        s.picture(&mut p, "Bricks", |ui| view::bricks(ui, &mut g, 0, false));
        let n = changed(&before, &p);
        most = most.max(n);
        sum += n;
        if !shown && g.score() > 400 && g.capsules().iter().any(|c| c.kind != 0) {
            shown = true;
            sheet("bricks-play", &mut p);
        }
    }
    eprintln!("Bricks: {frames} pictures, {} pixels change in each, {most} at most", sum / frames as u32);
    assert!(sum / (frames as u32) < 600, "a quiet screen");
    s.picture(&mut p, "Bricks", |ui| view::bricks(ui, &mut g, 0, false));
    sheet("bricks-cleared", &mut p);
}

#[test]
fn bricks_buttons_and_keys() {
    let mut s = Screen::new();
    let mut g = Bricks::new(bricks::Config::DEFAULT, 3);
    let mut p = white();
    let mut ask = |s: &mut Screen, g: &mut Bricks, i: hand_ui::Input, paused: bool| {
        s.picture(&mut p, "Bricks", |ui| view::bricks(ui, g, 7, paused));
        s.event(i, |ui| view::bricks(ui, g, 7, paused))
    };
    let at = |x: i32, y: i32| touch(Gesture::Tap(Point::new(x, y)));
    assert_eq!(ask(&mut s, &mut g, at(25, 303), false), Some(Ask::NewGame));
    assert_eq!(ask(&mut s, &mut g, at(75, 303), false), Some(Ask::Pause));
    assert_eq!(ask(&mut s, &mut g, at(215, 303), false), Some(Ask::Scores));
    assert_eq!(g.phase(), bricks::Phase::Serve, "none of them is a tap on the field");
    // A key that the pad already gave to the game does nothing here.
    assert_eq!(ask(&mut s, &mut g, hand_ui::Key::Enter.into(), false), None);
    assert_eq!(g.phase(), bricks::Phase::Serve);
    assert_eq!(ask(&mut s, &mut g, hand_ui::Key::Char('p').into(), false), Some(Ask::Pause));
    // Paused, a tap goes on and does not launch.
    assert_eq!(ask(&mut s, &mut g, at(100, 200), true), Some(Ask::Pause));
    assert_eq!(g.phase(), bricks::Phase::Serve);
    let mut pad = Pad::default();
    for down in [true, false] {
        g.input(pad.switch(Switch::Enter, down, 0).unwrap());
    }
    assert_eq!(g.phase(), bricks::Phase::Play);
    // Every look of a brick, a caught ball and all capsules.
    let mut cells = [bricks::EMPTY; bricks::CELLS];
    for (i, c) in cells.iter_mut().enumerate().take(60) {
        *c = [bricks::brick(1), bricks::brick(2), bricks::brick(3), bricks::SOLID][i / 12 % 4];
    }
    g.set_cells(&cells);
    for (i, k) in [bricks::Power::Wide, bricks::Power::Split, bricks::Power::Life].into_iter().enumerate() {
        g.drop_capsule(k, 40 + 60 * i as u8, 140);
    }
    let mut p = white();
    g.finger(Some(60));
    for _ in 0..3 {
        g.step();
    }
    s.picture(&mut p, "Bricks", |ui| view::bricks(ui, &mut g, 7, true));
    sheet("bricks-looks", &mut p);
    while !g.ended() {
        g.set_lives(1);
        assert!(g.place_ball(0, 10, 243 * bricks::ONE, 0, false, false));
        g.step();
    }
    s.picture(&mut p, "Bricks", |ui| view::bricks(ui, &mut g, 12_804, false));
    sheet("bricks-over", &mut p);
    assert_eq!(s.event(hand_ui::Key::Enter, |ui| view::bricks(ui, &mut g, 0, false)), Some(Ask::NewGame));
}

fn duel() -> salvo::Config {
    salvo::Config { kinds: [Kind::Human, Kind::Easy, Kind::Easy, Kind::Easy], ..salvo::Config::DEFAULT }
}

/// A shot by touch: aim, choose, fire, watch. While the view follows the shell
/// only the edges of the ground change.
#[test]
fn salvo_by_touch() {
    let mut s = Screen::new();
    let mut g = Salvo::new(duel(), 6);
    g.force_turn(0);
    let mut p = white();
    let tap = |x: i32, y: i32| touch(Gesture::Tap(Point::new(x, y)));
    // The view needs a moment to come to the tank.
    for _ in 0..60 {
        g.step();
    }
    let (px, py) = g.pivot(0);
    let at = Point::new(px as i32 - i32::from(g.camera()) + 50, CONTENT.bottom() - py as i32 - 70);
    s.event(touch(Gesture::Down(at)), |ui| view::salvo(ui, &mut g, 0));
    s.event(drag(at.x, at.y), |ui| view::salvo(ui, &mut g, 0));
    let t = g.tanks()[0];
    assert!((52..=57).contains(&t.angle), "towards the finger: {}", t.angle);
    assert!((690..=740).contains(&t.power), "as far as the finger: {}", t.power);
    s.picture(&mut p, "Salvo", |ui| view::salvo(ui, &mut g, 0));
    inside(&mut p, "Salvo", &mut s);
    sheet("salvo-aim", &mut p);

    // The weapon list, by touch.
    s.event(tap(200, 303), |ui| view::salvo(ui, &mut g, 0));
    assert_eq!(g.menu(), Some(0));
    s.picture(&mut p, "Salvo", |ui| view::salvo(ui, &mut g, 0));
    sheet("salvo-weapons", &mut p);
    s.event(tap(100, CONTENT.bottom() - 5 * 33 + 10), |ui| view::salvo(ui, &mut g, 0));
    assert_eq!((g.menu(), g.tanks()[0].weapon), (None, Weapon::Cluster as u8));
    // The whole world and back to a part of it.
    s.picture(&mut p, "Salvo", |ui| view::salvo(ui, &mut g, 0));
    s.event(tap(70, 303), |ui| view::salvo(ui, &mut g, 0));
    assert!(g.overview());
    s.picture(&mut p, "Salvo", |ui| view::salvo(ui, &mut g, 0));
    inside(&mut p, "Salvo", &mut s);
    sheet("salvo-map", &mut p);
    s.event(tap(239, 100), |ui| view::salvo(ui, &mut g, 0));
    assert!(!g.overview() && i32::from(g.camera()) + W == i32::from(g.width()));

    s.picture(&mut p, "Salvo", |ui| view::salvo(ui, &mut g, 0));
    // Not so far that it leaves the world.
    g.set_aim(0, 55, 480);
    s.event(tap(25, 303), |ui| view::salvo(ui, &mut g, 0));
    assert_eq!(g.phase(), Phase::Flight);
    let mut blasts = 0;
    let (mut frames, mut most, mut sum) = (0, 0, 0);
    while matches!(g.phase(), Phase::Flight | Phase::Settle) {
        frames += 1;
        for _ in 0..2 {
            g.step();
            g.check().unwrap();
        }
        let before = p.clone();
        s.picture(&mut p, "Salvo", |ui| view::salvo(ui, &mut g, 0));
        let n = changed(&before, &p);
        most = most.max(n);
        sum += n;
        if frames == 12 {
            sheet("salvo-flight", &mut p);
        }
        if (10..12).contains(&g.blast().age) {
            blasts += 1;
            let x = i32::from(g.blast().x) - i32::from(g.camera());
            assert!((0..W).contains(&x), "the view waits at the blast");
            sheet("salvo-blast", &mut p);
        }
    }
    assert!(blasts > 0, "it went off in sight");
    eprintln!("Salvo: {frames} pictures of a shot, {} pixels change in each, {most} at most", sum / frames);
    assert!(sum / frames < (W * H / 20) as u32, "a quiet screen");
}

/// Every phase and style has its picture, also with four tanks; a game of
/// computers is drawn to its end.
#[test]
fn salvo_pictures() {
    let mut s = Screen::new();
    let mut p = white();
    for (i, style) in Style::ALL.into_iter().enumerate() {
        let c = salvo::Config { style, players: 2 + i as u8 % 3, relief: 2, width: i as u8 % 4, ..duel() };
        let mut g = Salvo::new(c, 40 + i as u64);
        g.force_turn(0);
        for _ in 0..90 {
            g.step();
        }
        s.picture(&mut p, "Salvo", |ui| view::salvo(ui, &mut g, 0));
        inside(&mut p, "Salvo", &mut s);
        sheet(&format!("salvo-style-{i}"), &mut p);
        g.set_overview(true);
        s.picture(&mut p, "Salvo", |ui| view::salvo(ui, &mut g, 0));
        inside(&mut p, "Salvo", &mut s);
    }
    let two = salvo::Config { kinds: [Kind::Human; 4], rounds: 2, health: 25, ..salvo::Config::DEFAULT };
    let mut g = Salvo::new(two, 5);
    assert_eq!(g.phase(), Phase::Pass);
    s.picture(&mut p, "Salvo", |ui| view::salvo(ui, &mut g, 0));
    sheet("salvo-pass", &mut p);
    s.event(touch(Gesture::Tap(Point::new(100, 150))), |ui| view::salvo(ui, &mut g, 0));
    assert_eq!(g.phase(), Phase::Aim);
    g.set_health(1, 0);
    g.set_aim(0, 90, 0);
    g.input(Input::Press(Button::Ok));
    g.input(Input::Release(Button::Ok));
    while g.phase() != Phase::RoundOver {
        g.step();
    }
    s.picture(&mut p, "Salvo", |ui| view::salvo(ui, &mut g, 0));
    sheet("salvo-round", &mut p);
    s.event(touch(Gesture::Tap(Point::new(25, 303))), |ui| view::salvo(ui, &mut g, 0));
    assert_eq!(g.phase(), Phase::Shop);
    let had = g.tanks()[0].rounds(Weapon::Smoke as u8);
    s.event(touch(Gesture::Tap(Point::new(100, CONTENT.bottom() - 40))), |ui| view::salvo(ui, &mut g, 0));
    assert_eq!(g.tanks()[0].rounds(Weapon::Smoke as u8), had + 1, "bought by touch");
    s.picture(&mut p, "Salvo", |ui| view::salvo(ui, &mut g, 0));
    sheet("salvo-shop", &mut p);

    let c = salvo::Config { players: 4, kinds: [Kind::Expert; 4], rounds: 1, ..salvo::Config::DEFAULT };
    let mut g = Salvo::new(c, 1);
    let mut n = 0;
    while !g.ended() {
        for _ in 0..2 {
            g.step();
        }
        s.picture(&mut p, "Salvo", |ui| view::salvo(ui, &mut g, 0));
        n += 1;
        assert!(n < 60_000);
    }
    sheet("salvo-over", &mut p);
    assert_eq!(s.event(hand_ui::Key::Enter, |ui| view::salvo(ui, &mut g, 0)), Some(Ask::NewGame));
}

/// What a picture costs on the host in a release build:
/// `cargo test --release -p hand-games --test view cost -- --ignored --nocapture`.
#[test]
#[ignore = "measurement"]
fn cost() {
    let mut s = Screen::new();
    let mut p = white();
    let mut b = Bricks::new(bricks::Config::DEFAULT, 1);
    let mut g = Salvo::new(salvo::Config { relief: 2, style: Style::Mountains, ..duel() }, 1);
    let mut time = |name: &str, f: &mut dyn FnMut(&mut Screen, &mut Picture)| {
        let t = std::time::Instant::now();
        for _ in 0..2000 {
            f(&mut s, &mut p);
        }
        println!("{name}: {:.1} µs a picture", t.elapsed().as_secs_f64() * 1e6 / 2000.0);
    };
    time("title only", &mut |s, p| s.picture(p, "Game", |_| ()));
    time("Bricks", &mut |s, p| s.picture(p, "Game", |ui| view::bricks(ui, &mut b, 0, false)));
    time("Salvo", &mut |s, p| s.picture(p, "Game", |ui| view::salvo(ui, &mut g, 0)));
    g.set_overview(true);
    time("Salvo, the whole world", &mut |s, p| s.picture(p, "Game", |ui| view::salvo(ui, &mut g, 0)));
}
