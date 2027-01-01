//! `74c-blocks`: the well at the left, what one must know beside it.

use super::play::{Ask, FIELD, Table, drop_keys, idle_bar, notice, say_paused, tap_to_go_on};
use super::{grouped, time};
use crate::strings::Strings;
use hand_games::blocks::{ATTACK_STEPS, Active, Blocks, H, HIDDEN, LINES_GOAL, Mode, Phase, Piece, W};
use hand_games::{Button, Input, Session, steps_to_ms};
use hand_ui::font::{HEAD, SMALL, SMALL_BOLD, UI_BOLD};
use hand_ui::{CONTENT, Canvas, Dir, Gesture, Ink, Rect, Str, Ui, text};

const CELL: i32 = 13;
const X: i32 = 6;
const Y: i32 = CONTENT.y + 2;
/// The column beside the well.
const SIDE: i32 = 146;
/// Notices stand here.
const MIDDLE: i32 = 154;
/// A finger that drags the piece down this far makes it fall faster.
const PULL: i32 = 24;

pub fn view(ui: &mut Ui<'_>, t: &mut Table<'_>) -> Option<Ask> {
    let (live, s) = (t.is_live(), t.s);
    let Session::Blocks(g) = &mut t.shelf.session else { return None };
    if live {
        drop_keys(ui);
        touch(ui, g, t.hand);
    }
    if ui.drawing() {
        well(&mut ui.c, g);
        side(&mut ui.c, g, s, live);
    }
    let Session::Blocks(g) = &mut t.shelf.session else { return None };
    let (phase, mode, can_hold) = (g.phase(), g.config().mode, g.config().hold);
    if t.shelf.finish().is_some() {
        let head = match (phase, mode) {
            (Phase::Done, Mode::Lines40) => s.blocks_done[0],
            (Phase::Done, _) => s.blocks_done[1],
            _ => s.game_over,
        };
        let [a, b] = t.verdict();
        notice(ui, MIDDLE, head, [&a, &b]);
        return idle_bar(ui, t);
    }
    if t.paused {
        say_paused(ui, t, MIDDLE);
        let on = tap_to_go_on(ui, t);
        return idle_bar(ui, t).or(on);
    }
    let mut bar = ui.bar();
    let pause = bar.left(s.game_pause);
    let drop = bar.right(s.blocks_drop);
    let hold = can_hold && bar.right(s.blocks_hold);
    if let Session::Blocks(g) = &mut t.shelf.session {
        if hold {
            swap(g);
        }
        if drop {
            g.drop_now();
        }
    }
    (pause || ui.shortcut('p')).then_some(Ask::Pause)
}

fn swap(g: &mut Blocks) {
    g.input(Input::Press(Button::Menu));
    g.input(Input::Release(Button::Menu));
}

fn touch(ui: &mut Ui<'_>, g: &mut Blocks, hand: &mut super::play::Hand) {
    let let_go = |g: &mut Blocks, hand: &mut super::play::Hand| {
        if core::mem::take(&mut hand.down) {
            g.input(Input::Release(Button::Down));
        }
        hand.slid = 0;
    };
    if let Some(hand_ui::Input::Touch(Gesture::Cancel | Gesture::PinchEnd)) = ui.input() {
        let_go(g, hand);
        return;
    }
    let Some(gesture) = ui.gesture(FIELD) else { return };
    match gesture {
        Gesture::Down(_) => let_go(g, hand),
        Gesture::Tap(_) | Gesture::Lift(_) => {
            g.input(Input::Press(Button::Up));
            g.input(Input::Release(Button::Up));
        }
        Gesture::Drag { from, at, .. } => {
            let columns = (at.x - from.x) / CELL;
            g.shift_by(columns - hand.slid);
            hand.slid = columns;
            let down = at.y - from.y >= PULL && at.y - from.y > (at.x - from.x).abs();
            if down != hand.down {
                hand.down = down;
                g.input(if down { Input::Press(Button::Down) } else { Input::Release(Button::Down) });
            }
        }
        Gesture::Drop { swipe, .. } => {
            let_go(g, hand);
            match swipe {
                Some(Dir::Down) => _ = g.drop_now(),
                Some(Dir::Up) if g.config().hold => swap(g),
                _ => {}
            }
        }
        _ => return,
    }
    ui.take();
}

fn cell(x: i32, y: i32) -> Rect {
    Rect::new(X + x * CELL, Y + y * CELL, CELL - 1, CELL - 1)
}

fn well(c: &mut Canvas<'_>, g: &Blocks) {
    let (w, h) = (W as i32, H as i32);
    c.card(Rect::new(X - 2, Y - 2, w * CELL + 3, h * CELL + 3), 0, 1, Ink::Black, Ink::White);
    // Full rows go at once, and what is above comes down a moment later: two
    // small changes instead of a flash of both.
    let (going, _) = g.clearing();
    for y in (HIDDEN..HIDDEN + H).filter(|y| going >> y & 1 == 0) {
        for x in (0..W).filter(|x| g.cell(*x, y) != 0) {
            let r = cell(x as i32, (y - HIDDEN) as i32);
            c.fill(r, Ink::Black);
            c.fill(r.inset(4), Ink::White);
        }
    }
    let Some(a) = g.active() else { return };
    let seen = |a: Active| a.cells().into_iter().filter(|c| c.1 >= HIDDEN as i8);
    for (x, y) in g.ghost().into_iter().flat_map(seen) {
        c.frame(cell(x.into(), i32::from(y) - HIDDEN as i32), 1, Ink::Black);
    }
    for (x, y) in seen(a) {
        c.fill(cell(x.into(), i32::from(y) - HIDDEN as i32), Ink::Black);
    }
}

/// A piece beside the well, always at the same height.
fn sample(c: &mut Canvas<'_>, y: i32, p: Piece) {
    let up = i32::from(p == Piece::I);
    let left = p.cells(0).iter().map(|c| c.0).min().unwrap_or(0);
    for (i, j) in p.cells(0) {
        c.fill(Rect::new(SIDE + 14 + i32::from(i - left) * 11, y + (i32::from(j) - up) * 11, 10, 10), Ink::Black);
    }
}

/// `open`: what comes is shown. Under a notice it would only stick out, and a
/// pause is not there to think.
fn side(c: &mut Canvas<'_>, g: &Blocks, s: &Strings, open: bool) {
    let (y, mode) = (CONTENT.y, g.config().mode);
    c.fill(Rect::new(SIDE - 2, y, CONTENT.w - SIDE + 2, CONTENT.h), Ink::White);
    let clock = |steps: u32| time(steps_to_ms(steps));
    let (head, number) =
        if mode == Mode::Lines40 { (s.blocks_time, clock(g.steps())) } else { (s.game_score, grouped(g.score())) };
    c.label(SIDE, y + 7, 232 - SIDE, head, &SMALL_BOLD, Ink::Black);
    c.text_right(232, y + 20, &number, &HEAD, Ink::Black);
    let lines: Str<16> = match mode {
        Mode::Lines40 => text!("{} / {LINES_GOAL}", g.lines()),
        _ => text!("{}", g.lines()),
    };
    let second: (&str, Str<16>) = match mode {
        Mode::Attack => (s.blocks_time, clock(ATTACK_STEPS.saturating_sub(g.steps()))),
        _ => (s.blocks_level, text!("{}", g.level())),
    };
    for (dy, word, n) in [(44, s.blocks_lines, lines), (60, second.0, second.1)] {
        c.label(SIDE, y + dy, 232 - SIDE, word, &SMALL, Ink::Black);
        c.label_right(232, y + dy - 1, 224, &n, &UI_BOLD, Ink::Black);
    }
    if !open {
        return;
    }
    c.dots(SIDE, y + 76, 86, Ink::Black);
    c.label(SIDE, y + 84, 232 - SIDE, s.blocks_next, &SMALL_BOLD, Ink::Black);
    for k in 0..3 {
        if let Some(p) = g.next(k) {
            sample(c, y + 98 + 30 * k as i32, p);
        }
    }
    if g.config().hold {
        c.dots(SIDE, y + 188, 86, Ink::Black);
        c.label(SIDE, y + 196, 232 - SIDE, s.blocks_hold, &SMALL_BOLD, Ink::Black);
        if let Some(p) = g.held_piece() {
            sample(c, y + 212, p);
        }
    }
}
