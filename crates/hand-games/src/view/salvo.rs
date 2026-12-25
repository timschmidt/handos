//! Salvo: a line with the aim and the wind, and the world below it.

use super::{Ask, drop_game_keys, notice};
use crate::salvo::{
    Blast, DT, FAST, GRAVITY, Mode, POINT_REACH, POWER_MAX, Phase, SPECS, SUB, Salvo, Shell, TANK_H, TANK_HALF, VIEW_W,
    WEAPONS, WORLD_H, Weapon, cos_deg, sin_deg,
};
use hand_ui::font::{SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::{CONTENT, Canvas, Fill, Gesture, Ink, Rect, Row, Str, Ui, draw_row};

const LINE: i32 = CONTENT.h - WORLD_H as i32;
const WORLD: Rect = Rect::new(0, CONTENT.y + LINE, VIEW_W as i32, WORLD_H as i32);
/// Rows of the weapon list and the shop.
const ROW: i32 = 33;

impl Weapon {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Weapon::Shell => "Shell",
            Weapon::Heavy => "Heavy shell",
            Weapon::Cluster => "Cluster",
            Weapon::Roller => "Roller",
            Weapon::Digger => "Digger",
            Weapon::Dirt => "Dirt bomb",
            Weapon::Smoke => "Smoke",
        }
    }

    const fn what(self) -> &'static str {
        match self {
            Weapon::Shell => "Never runs out",
            Weapon::Heavy => "A bigger blast",
            Weapon::Cluster => "Splits into three at the top",
            Weapon::Roller => "Rolls downhill, then goes off",
            Weapon::Digger => "Cuts a trench first",
            Weapon::Dirt => "Buries, does not hurt",
            Weapon::Smoke => "Shows the wind",
        }
    }
}

/// The game with its command bar. A finger on the world aims while it is a
/// person's turn and moves the view otherwise; two fingers always move the
/// view. `best` is the best score so far.
pub fn salvo(ui: &mut Ui<'_>, g: &mut Salvo, best: u32) -> Option<Ask> {
    if !g.ended() {
        drop_game_keys(ui);
    }
    if g.phase() == Phase::Shop {
        shop(ui, g);
        return None;
    }
    if g.menu().is_some() {
        weapons(ui, g);
        return None;
    }
    touch(ui, g);
    if ui.drawing() {
        line(&mut ui.c, g);
        ui.c.clipped(WORLD, |c| world(c, g));
        say(ui, g, best);
    }
    bar(ui, g)
}

fn touch(ui: &mut Ui<'_>, g: &mut Salvo) {
    let Some(gesture) = ui.gesture(WORLD) else { return };
    let aiming = g.phase() == Phase::Aim;
    match gesture {
        Gesture::Pinch { dx, .. } if !g.overview() => g.look_by(-dx),
        // On the whole world a tap chooses the part to see again.
        Gesture::Tap(p) if g.overview() => {
            g.set_overview(false);
            g.look_by(p.x * i32::from(g.width()) / WORLD.w - WORLD.w / 2 - i32::from(g.camera()));
        }
        Gesture::Down(p) | Gesture::Drag { at: p, .. } if aiming && !g.overview() => {
            g.point(p.x + i32::from(g.camera()), WORLD.bottom() - p.y);
        }
        Gesture::Drag { dx, .. } if !aiming && !g.overview() => g.look_by(-dx),
        Gesture::Tap(_) if matches!(g.phase(), Phase::Pass | Phase::RoundOver) => ok(g),
        _ => return,
    }
    ui.take();
}

fn ok(g: &mut Salvo) {
    g.input(crate::Input::Press(crate::Button::Ok));
    g.input(crate::Input::Release(crate::Button::Ok));
}

fn bar(ui: &mut Ui<'_>, g: &mut Salvo) -> Option<Ask> {
    let me = usize::from(g.turn());
    let (phase, overview) = (g.phase(), g.overview());
    let mut bar = ui.bar();
    match phase {
        Phase::Over => {
            if bar.left(hand_ui::Button::new("New").enter()) {
                return Some(Ask::NewGame);
            }
            if bar.right("Scores") {
                return Some(Ask::Scores);
            }
            return None;
        }
        Phase::Pass | Phase::RoundOver => {
            if bar.left(if phase == Phase::Pass { "Ready" } else { "Go on" }) {
                ok(g);
            }
            return None;
        }
        Phase::Aim => {
            if bar.left("Fire") {
                g.shoot();
                return None;
            }
            let t = &g.tanks()[me];
            let w = Weapon::from_u8(t.weapon).unwrap_or(Weapon::Shell);
            let text = match t.rounds(t.weapon) {
                u8::MAX => Str::<24>::from(w.name()),
                n => Str::format(format_args!("{}: {n}", w.name())),
            };
            if bar.pop(&text) {
                g.open_menu();
                return None;
            }
        }
        _ => {
            if bar.left(hand_ui::Button::new("Fast").on(g.fast())) {
                ok(g);
            }
        }
    }
    if bar.left(hand_ui::Button::new("Map").on(overview)) {
        g.set_overview(!overview);
    }
    None
}

fn player(g: &Salvo, i: u8) -> Str<16> {
    let k = g.config().kinds.get(usize::from(i)).copied().unwrap_or_default();
    match (k.is_computer(), g.config().humans()) {
        (false, 1) => Str::from("You"),
        (false, _) => Str::format(format_args!("Player {}", i + 1)),
        (true, _) => Str::format(format_args!("Computer {}", i + 1)),
    }
}

fn line(c: &mut Canvas<'_>, g: &Salvo) {
    let y = CONTENT.y;
    c.fill(Rect::new(0, y, CONTENT.w, LINE - 1), Ink::White);
    c.fill(Rect::new(0, y + LINE - 1, CONTENT.w, 1), Ink::Black);
    let y = y + 7;
    let x = c.text(6, y, &player(g, g.turn()), &UI_BOLD, Ink::Black) + 8;
    if let (Phase::Aim | Phase::Turn, Some(t)) = (g.phase(), g.tanks().get(usize::from(g.turn()))) {
        // Degrees from the ground on the side it points to, as one thinks.
        let up = if t.facing_right() { t.angle } else { 180 - t.angle };
        c.text(x, y, &Str::<24>::format(format_args!("{up}°  {}.{} %", t.power / 10, t.power % 10)), &UI, Ink::Black);
    }
    // The wind as an arrow as long as it is strong, and its speed.
    let w = g.wind_tenths();
    let most = i32::from(g.config().wind).max(1) * 10;
    let text = Str::<16>::format(format_args!("{}.{}", w.abs() / 10, w.abs() % 10));
    let x = c.text_right(CONTENT.w - 6, y, &text, &UI, Ink::Black) - 5;
    if w != 0 {
        let len = 9 + 17 * i32::from(w.abs()) / most;
        let (tail, head, back) = if w > 0 { (x - len, x, -1) } else { (x, x - len, 1) };
        c.line((tail, y + 4), (head, y + 4), 2, Ink::Black);
        for k in 1..=4 {
            let (a, b) = (head + back * k, 2 * k);
            c.fill(Rect::new(a, y + 4 - b / 2, 1, b), Ink::Black);
        }
    }
    if let Some(s) = g.timer_left() {
        let text = Str::<8>::format(format_args!("{s} s"));
        c.text_right(x - 32, y, &text, if s <= 5 { &UI_BOLD } else { &UI }, Ink::Black);
    }
}

/// Where the world is on the screen.
#[derive(Clone, Copy)]
struct Scale {
    cam: i32,
    /// World pixels per screen pixel, as a fraction of the view's width.
    num: i32,
}

impl Scale {
    fn of(g: &Salvo) -> Self {
        if g.overview() {
            Self { cam: 0, num: i32::from(g.width()) }
        } else {
            Self { cam: i32::from(g.camera()), num: WORLD.w }
        }
    }

    fn whole(self) -> bool {
        self.num == WORLD.w
    }

    /// A length in screen pixels.
    fn len(self, px: i32) -> i32 {
        px * WORLD.w / self.num
    }

    /// The column of the world at the screen's column `x`.
    fn column(self, x: i32) -> i32 {
        self.cam + x * self.num / WORLD.w
    }

    fn at(self, x: i32, y: i32) -> (i32, i32) {
        (WORLD.x + self.len(x - self.cam), WORLD.bottom() - self.len(y))
    }

    fn at_f(self, (x, y): (f32, f32)) -> (i32, i32) {
        // Far shells are still on their way; the canvas cuts them off.
        self.at((x as i32).clamp(-4000, 4000), (y as i32).clamp(-4000, 4000))
    }
}

fn world(c: &mut Canvas<'_>, g: &Salvo) {
    let s = Scale::of(g);
    ground(c, g, s);
    for (i, t) in g.tanks().iter().enumerate() {
        if t.alive() {
            tank(c, g, s, i);
        }
    }
    if g.phase() == Phase::Aim {
        guide(c, g, s);
    }
    for p in g.puffs().iter().filter(|p| p.age > 0) {
        let (x, y) = p.px();
        let (x, y) = s.at(i32::from(x), i32::from(y));
        let r = s.len(5 + i32::from(p.age.min(600) / 100)).max(3);
        c.disc(Rect::new(x - r, y - r, 2 * r, 2 * r), Ink::White);
        c.ring(Rect::new(x - r, y - r, 2 * r, 2 * r), 1, Ink::Black);
    }
    for sh in g.shells().iter().filter(|s| s.active()) {
        shell(c, g, s, sh);
    }
    if g.blast().shown() {
        blast(c, s, g.blast());
    }
}

/// Sky, water and ground, 32 pixels at a time.
fn ground(c: &mut Canvas<'_>, g: &Salvo, s: Scale) {
    // The height of the ground at each column of the screen. A column of the
    // whole world shows the highest of those it stands for.
    let mut top = [0i32; WORLD.w as usize];
    for (x, t) in top.iter_mut().enumerate() {
        let (from, to) = (s.column(x as i32), s.column(x as i32 + 1));
        let h = (from..to.max(from + 1)).map(|x| g.height(x)).max().unwrap_or(0);
        *t = s.len(i32::from(h));
    }
    let water = s.len(i32::from(g.water()));
    for (k, part) in top.chunks(32).enumerate() {
        let x = WORLD.x + 32 * k as i32;
        let (low, high) = part.iter().fold((i32::MAX, 0), |(lo, hi), &h| (lo.min(h), hi.max(h)));
        for up in 0..WORLD.h {
            let y = WORLD.bottom() - 1 - up;
            // Lines lie still when the view moves sideways.
            let mut black = match up {
                _ if up >= water => 0,
                _ if up + 1 == water => u32::MAX,
                _ => Fill::Lines.row(x, y),
            };
            if up < low {
                black = u32::MAX;
            } else if up < high {
                let solid = part.iter().enumerate().filter(|(_, h)| up < **h);
                black |= solid.fold(0, |m, (i, _)| m | 1 << (31 - i));
            }
            c.bits(x, y, u32::MAX, black);
        }
    }
}

/// A tank with its health above it. The first player's is black, the second's
/// white; a number tells more than two apart.
fn tank(c: &mut Canvas<'_>, g: &Salvo, s: Scale, i: usize) {
    let t = &g.tanks()[i];
    let (x, y) = s.at(i32::from(t.x), i32::from(t.y_px()));
    let (half, h) = (i32::from(TANK_HALF), i32::from(TANK_H));
    if !s.whole() {
        // On the whole world a tank is a sign, not to scale.
        let r = Rect::new(x - 4, y - 7, 9, 7);
        c.fill(r.inset(-1), Ink::White);
        c.fill(r, Ink::Black);
        if i % 2 == 1 {
            c.fill(r.inset(2), Ink::White);
        }
        number(c, x, y - 18, i);
        return;
    }
    let (px, py) = g.pivot(i);
    let pivot = s.at_f((px, py));
    let tip = |len: f32| {
        let (dx, dy) = (cos_deg(t.angle) * len, sin_deg(t.angle) * len);
        s.at_f((px + dx, py + dy))
    };
    // A white edge keeps it apart from the ground beside it.
    c.line(pivot, tip(12.0), 5, Ink::White);
    c.round(Rect::new(x - half - 1, y - h - 1, 2 * half + 3, h + 1), 2, Ink::White);
    c.line(pivot, tip(11.0), 3, Ink::Black);
    c.round(Rect::new(x - 4, y - h, 9, 5), 2, Ink::Black);
    c.round(Rect::new(x - half, y - 4, 2 * half + 1, 4), 1, Ink::Black);
    if i % 2 == 1 {
        c.fill(Rect::new(x - 2, y - h + 2, 5, 2), Ink::White);
        c.fill(Rect::new(x - half + 2, y - 3, 2 * half - 3, 2), Ink::White);
    }
    let bar = Rect::new(x - 10, y - h - 21, 21, 5);
    c.fill(bar.inset(-1), Ink::White);
    c.frame(bar, 1, Ink::Black);
    let full = i32::from(g.config().health).max(1);
    let left = (19 * i32::from(t.health) + full - 1) / full;
    c.fill(Rect::new(bar.x + 1, bar.y + 1, left, 3), Ink::Black);
    if g.tanks().len() > 2 {
        number(c, x, bar.y - 12, i);
    }
    // Whose turn it is.
    if usize::from(g.turn()) == i && matches!(g.phase(), Phase::Aim | Phase::Think | Phase::Turn) {
        let y = bar.y - if g.tanks().len() > 2 { 18 } else { 7 };
        for k in 0..4 {
            c.fill(Rect::new(x - 3 + k, y + k, 7 - 2 * k, 1), Ink::Black);
        }
    }
}

fn number(c: &mut Canvas<'_>, x: i32, y: i32, i: usize) {
    let text = Str::<4>::format(format_args!("{}", i + 1));
    c.fill(Rect::new(x - 4, y - 1, 9, 10), Ink::White);
    c.text_centre(x + 1, y, &text, &SMALL_BOLD, Ink::Black);
}

/// Dots from the barrel in the direction of the shot, as far as the power
/// goes: under a finger that aims, the last one is where the finger is.
fn guide(c: &mut Canvas<'_>, g: &Salvo, s: Scale) {
    let i = usize::from(g.turn());
    let Some(t) = g.tanks().get(i).filter(|_| s.whole()) else { return };
    let (px, py) = g.pivot(i);
    let end = i32::from(t.power) * POINT_REACH as i32 / i32::from(POWER_MAX);
    for d in (20..=end.max(20)).step_by(10) {
        let (x, y) = s.at_f((px + cos_deg(t.angle) * d as f32, py + sin_deg(t.angle) * d as f32));
        let size = if d + 10 > end { 5 } else { 3 };
        let r = Rect::new(x - size / 2, y - size / 2, size, size);
        c.disc(r.inset(-1), Ink::White);
        c.disc(r, Ink::Black);
    }
}

/// A shell as the streak of its last three pictures, so that each pixel is
/// black for long enough to be seen; above the screen, an arrow under it.
fn shell(c: &mut Canvas<'_>, g: &Salvo, s: Scale, sh: &Shell) {
    let (x, y) = s.at_f(sh.px());
    if y < WORLD.y {
        for k in 0..6 {
            c.fill(Rect::new(x - k, WORLD.y + 3 + k, 2 * k + 1, 1), Ink::Black);
        }
        return;
    }
    if sh.mode == Mode::Fly {
        let steps = 2 * SUB * if g.fast() { FAST } else { 1 };
        // Back along the parabola through where it is now; the air matters
        // little over so short a time.
        let gravity = GRAVITY[usize::from(g.config().gravity.min(3))];
        let age = f32::from(sh.t) * DT;
        let mut from = (x, y);
        for k in 1..=6 {
            let back = ((k * steps) as f32 * DT / 2.0).min(age);
            let old = Shell { x: sh.x - sh.vx * back, y: sh.y - sh.vy * back - gravity * back * back / 2.0, ..*sh };
            let to = s.at_f(old.px());
            c.line(from, to, 3, Ink::Black);
            from = to;
        }
    }
    let r = if s.whole() { 3 } else { 2 };
    c.disc(Rect::new(x - r, y - r, 2 * r + 1, 2 * r + 1), Ink::Black);
}

/// Black while it grows, then a ring for a moment, then only the crater.
fn blast(c: &mut Canvas<'_>, s: Scale, b: Blast) {
    if b.age >= 24 {
        return;
    }
    let (x, y) = s.at(i32::from(b.x), i32::from(b.y));
    let full = s.len(i32::from(b.r)).max(3);
    let r = (full * (i32::from(b.age) + 2) / 8).min(full);
    let at = |r: i32| Rect::new(x - r, y - r, 2 * r + 1, 2 * r + 1);
    c.disc(at(r + 2), Ink::White);
    if b.age < 12 {
        c.disc(at(r), Ink::Black);
    } else {
        c.ring(at(r), 2, Ink::Black);
    }
}

fn say(ui: &mut Ui<'_>, g: &Salvo, best: u32) {
    let middle = WORLD.y + 44;
    match g.phase() {
        Phase::Pass => {
            let head = Str::<24>::format(format_args!("Pass to {}", player(g, g.turn())));
            notice(ui, middle, &head, ["Tap when you are ready", ""]);
        }
        Phase::RoundOver | Phase::Over => {
            let who = if g.phase() == Phase::Over { g.leader() } else { g.round_winner() };
            let part = if g.phase() == Phase::Over { "" } else { " the round" };
            let head = match who.map(|i| player(g, i)) {
                Some(p) if p == "You" => Str::<32>::format(format_args!("You win{part}")),
                Some(p) => Str::format(format_args!("{p} wins{part}")),
                None => Str::from("Nobody wins"),
            };
            let mut points = Str::<48>::new();
            for t in g.tanks() {
                points.push_str(if points.is_empty() { "Points: " } else { " to " });
                points.push_str(&Str::<8>::format(format_args!("{}", t.score)));
            }
            let second = if g.phase() == Phase::Over {
                Str::<24>::format(format_args!("Best {}", super::grouped(best)))
            } else {
                Str::format(format_args!("Round {} of {}", g.round() + 1, g.config().rounds))
            };
            notice(ui, middle, &head, [&points, &second]);
        }
        _ => {}
    }
}

/// The weapon list over the world: tap one, or choose with the keys.
fn weapons(ui: &mut Ui<'_>, g: &mut Salvo) {
    let (me, on) = (usize::from(g.turn()), g.menu());
    head(ui, "Choose a weapon", "");
    for w in Weapon::ALL {
        let n = g.tanks()[me].rounds(w as u8);
        let value = if n == u8::MAX { Str::<8>::new() } else { Str::format(format_args!("{n}")) };
        let r = row_at(i32::from(w as u8));
        let what = if n == 0 { "None left" } else { w.what() };
        let row = Row::new(w.name()).second(what).value(&value);
        let hit = ui.touched(r);
        draw_row(&mut ui.c, r, &row, on == Some(w as u8) || hit.lit);
        if hit.clicked {
            g.choose(w as u8);
        }
    }
    if ui.bar().left("Back") {
        g.close_menu();
    }
}

/// The shop between two rounds.
fn shop(ui: &mut Ui<'_>, g: &mut Salvo) {
    let p = g.turn();
    let t = g.tanks()[usize::from(p)];
    let title = Str::<24>::format(format_args!("Shop: {}", player(g, p)));
    head(ui, &title, &Str::<16>::format(format_args!("{} credits", t.credits)));
    for w in 1..WEAPONS as u8 {
        let price = SPECS[usize::from(w)].price;
        let value = Str::<16>::format(format_args!("{price}"));
        let dear = if t.credits < price { ". Not enough credits" } else { "" };
        let what = Str::<48>::format(format_args!("You have {}{dear}", t.rounds(w)));
        let r = row_at(i32::from(w) - 1);
        let name = Weapon::from_u8(w).map_or("", Weapon::name);
        let hit = ui.touched(r);
        draw_row(&mut ui.c, r, &Row::new(name).second(&what).value(&value), g.shop_row() == w || hit.lit);
        if hit.clicked {
            g.press_row(w);
        }
    }
    ui.c.fill(Rect::new(0, row_at(6).y, CONTENT.w, CONTENT.bottom() - row_at(6).y), Ink::White);
    let done = g.shop_row() == 7;
    if ui.bar().left(hand_ui::Button::new("Done").on(done)) {
        g.press_row(7);
    }
}

fn row_at(i: i32) -> Rect {
    Rect::new(0, CONTENT.bottom() - (WEAPONS as i32 - i) * ROW, CONTENT.w, ROW)
}

fn head(ui: &mut Ui<'_>, title: &str, right: &str) {
    let r = Rect::new(0, CONTENT.y, CONTENT.w, row_at(0).y - CONTENT.y);
    ui.c.fill(r, Ink::White);
    ui.c.text(8, r.y + 11, title, &UI_BOLD, Ink::Black);
    ui.c.text_right(CONTENT.w - 8, r.y + 12, right, &SMALL, Ink::Black);
    ui.c.hline(0, r.bottom() - 1, CONTENT.w);
}
