//! `74e-salvo` and `74k-weapons`: a line with the aim and the wind, and the
//! world below it, as wide as the screen.

use super::play::{Ask, Table, drop_keys, idle_bar, notice};
use hand_games::salvo::{
    Blast, DT, FAST, GRAVITY, Mode, POINT_REACH, POWER_MAX, Phase, SPECS, SUB, Salvo, Shell, TANK_H, TANK_HALF, VIEW_W,
    WEAPONS, WORLD_H, Weapon, cos_deg, sin_deg,
};
use hand_games::{Input, Session};
use hand_ui::font::{SMALL, UI, UI_BOLD};
use hand_ui::{Button, CONTENT, Canvas, Fill, Gesture, Ink, Rect, Row, Str, Ui, draw_row, text};

use crate::strings::Strings;

const LINE: i32 = CONTENT.h - WORLD_H as i32;
const WORLD: Rect = Rect::new(0, CONTENT.y + LINE, VIEW_W as i32, WORLD_H as i32);
/// Rows of the weapon list and the shop.
const ROW: i32 = 33;

/// A shell flies.
pub fn flies(g: &Salvo) -> bool {
    matches!(g.phase(), Phase::Flight | Phase::Settle)
}

/// Something moves without a hand.
pub fn moves(g: &Salvo) -> bool {
    flies(g) || matches!(g.phase(), Phase::Think | Phase::Turn) || g.puffs().iter().any(|p| p.age > 0)
}

pub fn view(ui: &mut Ui<'_>, t: &mut Table<'_>) -> Option<Ask> {
    let (over, s) = (t.shelf.finish().is_some(), t.s);
    let best = t.verdict();
    let Session::Salvo(g) = &mut t.shelf.session else { return None };
    if !over {
        drop_keys(ui);
        if g.phase() == Phase::Shop {
            shop(ui, g, s);
            return None;
        }
        if g.menu().is_some() {
            weapons(ui, g, s);
            return None;
        }
        touch(ui, g);
    }
    if ui.drawing() {
        line(&mut ui.c, g, s);
        ui.c.clipped(WORLD, |c| world(c, g));
        say(ui, g, s, &best[1]);
    }
    if over {
        return idle_bar(ui, t);
    }
    bar(ui, g, s);
    None
}

fn touch(ui: &mut Ui<'_>, g: &mut Salvo) {
    match ui.gesture(WORLD) {
        Some(Gesture::Down(p) | Gesture::Hold(p) | Gesture::Drag { at: p, .. }) if g.phase() == Phase::Aim => {
            g.point(p.x, WORLD.bottom() - p.y);
        }
        Some(Gesture::Tap(_)) if matches!(g.phase(), Phase::Pass | Phase::RoundOver) => ok(g),
        _ => return,
    }
    ui.take();
}

fn ok(g: &mut Salvo) {
    g.input(Input::Press(hand_games::Button::Ok));
    g.input(Input::Release(hand_games::Button::Ok));
}

fn bar(ui: &mut Ui<'_>, g: &mut Salvo, s: &Strings) {
    let mut bar = ui.bar();
    match g.phase() {
        Phase::Pass if bar.left(s.salvo_ready) => ok(g),
        Phase::RoundOver if bar.left(s.game_go_on) => ok(g),
        Phase::Aim => {
            let t = &g.tanks()[usize::from(g.turn())];
            let name = s.salvo_weapons[usize::from(t.weapon).min(WEAPONS - 1)].0;
            let text: Str<32> = match t.rounds(t.weapon) {
                u8::MAX => name.into(),
                n => text!("{name}: {n}"),
            };
            let (fire, choose) = (bar.left(s.salvo_fire), bar.pop(&text));
            if fire {
                g.shoot();
            } else if choose {
                g.open_menu();
            }
        }
        Phase::Think | Phase::Turn | Phase::Flight | Phase::Settle
            if bar.left(Button::new(s.salvo_fast).on(g.fast())) =>
        {
            ok(g);
        }
        _ => {}
    }
}

fn player(g: &Salvo, i: u8, s: &Strings) -> Str<16> {
    let k = g.config().kinds.get(usize::from(i)).copied().unwrap_or_default();
    match (k.is_computer(), g.config().humans()) {
        (true, _) => s.salvo_computer.into(),
        (false, 1) => s.salvo_you.into(),
        (false, _) => text!("{} {}", s.salvo_player, i + 1),
    }
}

fn line(c: &mut Canvas<'_>, g: &Salvo, s: &Strings) {
    c.fill(Rect::new(0, CONTENT.y + LINE - 1, CONTENT.w, 1), Ink::Black);
    let y = CONTENT.y + 7;
    let x = c.label(6, y, 226, &player(g, g.turn(), s), &UI_BOLD, Ink::Black) + 8;
    if let (Phase::Aim | Phase::Turn, Some(t)) = (g.phase(), g.tanks().get(usize::from(g.turn()))) {
        // Degrees from the ground on the side it points to, as one thinks.
        let up = if t.facing_right() { t.angle } else { 180 - t.angle };
        c.label(x, y, 232 - x, &text!("{up}°  {}.{} %", t.power / 10, t.power % 10) as &Str<24>, &UI, Ink::Black);
    }
    // The wind as an arrow as long as it is strong, and its speed.
    let w = g.wind_tenths();
    let most = i32::from(g.config().wind).max(1) * 10;
    let text: Str<16> = text!("{}.{}", w.abs() / 10, w.abs() % 10);
    let x = c.label_right(CONTENT.w - 6, y, CONTENT.w - 6 - 8, &text, &UI, Ink::Black) - 5;
    if w != 0 {
        let len = 9 + 17 * i32::from(w.abs()) / most;
        // The end that points somewhere, and the way back from it.
        let (head, back) = if w > 0 { (x, -1) } else { (x - len, 1) };
        c.fill(Rect::new(x - len, y + 3, len, 2), Ink::Black);
        for k in 1..=4 {
            c.fill(Rect::new(head + back * k - i32::from(w < 0), y + 4 - k, 1, 2 * k), Ink::Black);
        }
    }
}

/// A place in the world on the screen.
fn at(x: i32, y: i32) -> (i32, i32) {
    (WORLD.x + x, WORLD.bottom() - y)
}

fn at_f((x, y): (f32, f32)) -> (i32, i32) {
    // Far shells are still on their way; the canvas cuts them off.
    at((x as i32).clamp(-4000, 4000), (y as i32).clamp(-4000, 4000))
}

fn world(c: &mut Canvas<'_>, g: &Salvo) {
    c.fill(WORLD, Ink::White);
    // Water first; the ground stands in it.
    let water = i32::from(g.water());
    if water > 0 {
        let r = Rect::new(0, WORLD.bottom() - water, WORLD.w, water);
        c.pattern(r, Fill::Lines);
        c.fill(Rect::new(0, r.y, r.w, 1), Ink::Black);
    }
    for x in 0..WORLD.w {
        let h = i32::from(g.height(x));
        c.fill(Rect::new(x, WORLD.bottom() - h, 1, h), Ink::Black);
    }
    for (i, _) in g.tanks().iter().enumerate().filter(|(_, t)| t.alive()) {
        tank(c, g, i);
    }
    if g.phase() == Phase::Aim {
        guide(c, g);
    }
    for p in g.puffs().iter().filter(|p| p.age > 0) {
        let (x, y) = p.px();
        let (x, y) = at(x.into(), y.into());
        let r = 5 + i32::from(p.age.min(600) / 100);
        let r = Rect::new(x - r, y - r, 2 * r, 2 * r);
        c.disc(r, Ink::White);
        c.ring(r, 1, Ink::Black);
    }
    for sh in g.shells().iter().filter(|s| s.active()) {
        shell(c, g, sh);
    }
    if g.blast().shown() {
        blast(c, g.blast());
    }
}

/// A tank with its health above it. The first player's is black, the second's
/// has white in it.
fn tank(c: &mut Canvas<'_>, g: &Salvo, i: usize) {
    let t = &g.tanks()[i];
    let (x, y) = at(t.x.into(), t.y_px().into());
    let (half, h) = (i32::from(TANK_HALF), i32::from(TANK_H));
    let (px, py) = g.pivot(i);
    let pivot = at_f((px, py));
    let tip = |len: f32| at_f((px + cos_deg(t.angle) * len, py + sin_deg(t.angle) * len));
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
    // Whose turn it is.
    if usize::from(g.turn()) == i && matches!(g.phase(), Phase::Aim | Phase::Think | Phase::Turn) {
        for k in 0..4 {
            c.fill(Rect::new(x - 3 + k, bar.y - 7 + k, 7 - 2 * k, 1), Ink::Black);
        }
    }
}

/// Dots from the barrel in the direction of the shot, as far as the power
/// goes: under a finger that aims, the last one is where the finger is.
fn guide(c: &mut Canvas<'_>, g: &Salvo) {
    let i = usize::from(g.turn());
    let Some(t) = g.tanks().get(i) else { return };
    let (px, py) = g.pivot(i);
    let end = i32::from(t.power) * POINT_REACH as i32 / i32::from(POWER_MAX);
    for d in (20..=end.max(20)).step_by(10) {
        let (x, y) = at_f((px + cos_deg(t.angle) * d as f32, py + sin_deg(t.angle) * d as f32));
        let size = if d + 10 > end { 5 } else { 3 };
        let r = Rect::new(x - size / 2, y - size / 2, size, size);
        c.disc(r.inset(-1), Ink::White);
        c.disc(r, Ink::Black);
    }
}

/// A shell as the streak of its last three pictures, so that each pixel is
/// black for long enough to be seen; above the screen, an arrow under it.
fn shell(c: &mut Canvas<'_>, g: &Salvo, sh: &Shell) {
    /// Logic steps in three pictures, at the half speed of a flight.
    const STEPS: u32 = 8;
    let (x, y) = at_f(sh.px());
    if y < WORLD.y {
        for k in 0..6 {
            c.fill(Rect::new(x - k, WORLD.y + 3 + k, 2 * k + 1, 1), Ink::Black);
        }
        return;
    }
    if sh.mode == Mode::Fly {
        let step = SUB * if g.fast() { FAST } else { 1 };
        // Back along the parabola through where it is now; the air matters
        // little over so short a time.
        let gravity = GRAVITY[usize::from(g.config().gravity.min(3))];
        let age = f32::from(sh.t) * DT;
        let mut from = (x, y);
        for k in 1..=STEPS {
            let back = ((k * step) as f32 * DT).min(age);
            let old = Shell { x: sh.x - sh.vx * back, y: sh.y - sh.vy * back - gravity * back * back / 2.0, ..*sh };
            let to = at_f(old.px());
            c.line(from, to, 3, Ink::Black);
            from = to;
        }
    }
    c.disc(Rect::new(x - 3, y - 3, 7, 7), Ink::Black);
}

/// Black while it grows, then a ring for a moment, then only the crater.
fn blast(c: &mut Canvas<'_>, b: Blast) {
    if b.age >= 24 {
        return;
    }
    let (x, y) = at(b.x.into(), b.y.into());
    let full = i32::from(b.r).max(3);
    let r = (full * (i32::from(b.age) + 2) / 8).min(full);
    let ball = |r: i32| Rect::new(x - r, y - r, 2 * r + 1, 2 * r + 1);
    c.disc(ball(r + 2), Ink::White);
    if b.age < 12 {
        c.disc(ball(r), Ink::Black);
    } else {
        c.ring(ball(r), 2, Ink::Black);
    }
}

fn say(ui: &mut Ui<'_>, g: &Salvo, s: &Strings, best: &str) {
    let middle = WORLD.y + 44;
    let over = match g.phase() {
        Phase::Pass => {
            let head: Str<32> = text!("{} {}", s.salvo_pass, player(g, g.turn(), s));
            return notice(ui, middle, &head, [s.salvo_pass_why, ""]);
        }
        Phase::RoundOver => false,
        Phase::Over => true,
        _ => return,
    };
    let who = if over { g.leader() } else { g.round_winner() };
    let [you, you_round, one, one_round] = s.salvo_wins;
    let head: Str<48> = match who {
        Some(i) if g.config().humans() == 1 && !g.config().kinds[usize::from(i)].is_computer() => {
            if over { you } else { you_round }.into()
        }
        Some(i) => text!("{} {}", player(g, i, s), if over { one } else { one_round }),
        None => s.salvo_nobody.into(),
    };
    let mut points: Str<48> = s.salvo_points.into();
    for (i, t) in g.tanks().iter().enumerate() {
        if i > 0 {
            points.push_str(" ");
            points.push_str(s.salvo_to);
        }
        points.push_str(&text!(" {}", t.score) as &Str<8>);
    }
    let round: Str<32> = text!("{} {} / {}", s.salvo_round, g.round() + 1, g.config().rounds);
    notice(ui, middle, &head, [&points, if over { best } else { &round }]);
}

/// The weapon list in place of the world: tap one, or choose with the keys.
fn weapons(ui: &mut Ui<'_>, g: &mut Salvo, s: &Strings) {
    let (me, on) = (usize::from(g.turn()), g.menu());
    head(ui, s.salvo_choose, "");
    for (w, (name, what)) in Weapon::ALL.into_iter().zip(s.salvo_weapons) {
        let w = w as u8;
        let n = g.tanks()[me].rounds(w);
        let value: Str<8> = if n == u8::MAX { Str::new() } else { text!("{n}") };
        let r = row_at(w.into());
        let row = Row::new(name).second(if n == 0 { s.salvo_none_left } else { what }).value(&value);
        let hit = ui.touched(r);
        draw_row(&mut ui.c, r, &row, on == Some(w) || hit.lit);
        if hit.clicked {
            g.choose(w);
        }
    }
    if ui.bar().left(s.back) {
        g.close_menu();
    }
}

/// The shop between two rounds.
fn shop(ui: &mut Ui<'_>, g: &mut Salvo, s: &Strings) {
    // The row under the last weapon: the way out.
    const DONE: u8 = 7;
    let p = g.turn();
    let t = g.tanks()[usize::from(p)];
    let title: Str<32> = text!("{} {}", s.salvo_shop, player(g, p, s));
    head(ui, &title, &text!("{} {}", t.credits, s.salvo_credits) as &Str<24>);
    for w in 1..WEAPONS as u8 {
        let price = SPECS[usize::from(w)].price;
        let what: Str<48> =
            if t.credits < price { s.salvo_dear.into() } else { text!("{} {}", s.salvo_have, t.rounds(w)) };
        let r = row_at(i32::from(w) - 1);
        let hit = ui.touched(r);
        let row = Row::new(s.salvo_weapons[usize::from(w)].0).second(&what);
        draw_row(&mut ui.c, r, &row.value(&text!("{price}") as &Str<8>), g.shop_row() == w || hit.lit);
        if hit.clicked {
            g.press_row(w);
        }
    }
    let done = g.shop_row() == DONE;
    if ui.bar().left(Button::new(s.done).on(done)) {
        g.press_row(DONE);
    }
}

fn row_at(i: i32) -> Rect {
    Rect::new(0, CONTENT.y + 33 + i * ROW, CONTENT.w, ROW)
}

fn head(ui: &mut Ui<'_>, title: &str, right: &str) {
    ui.c.label(8, CONTENT.y + 11, 224, title, &UI_BOLD, Ink::Black);
    ui.c.label_right(CONTENT.w - 8, CONTENT.y + 12, CONTENT.w - 8 - 8, right, &SMALL, Ink::Black);
    ui.c.hline(0, CONTENT.y + 32, CONTENT.w);
}
