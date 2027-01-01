//! `74d-bricks`: a line with the score, and the field below it.

use super::grouped;
use super::play::{Ask, Table, drop_keys, idle_bar, notice, say_paused, tap_to_go_on};
use hand_games::bricks::{
    BALL, BRICK_H, BRICK_W, BRICKS_X, BRICKS_Y, Bricks, CAP_H, CAP_W, CATCH_STEPS, COLS, FIELD_H, FIELD_W, ONE,
    PADDLE_H, PADDLE_Y, Phase, Power, ROWS, SOLID, hits_left,
};
use hand_games::{Button, Input, Session};
use hand_ui::font::{SMALL_BOLD, UI, UI_BOLD};
use hand_ui::{CONTENT, Canvas, Fill, Gesture, Ink, Rect, Str, Ui, text};

/// The score line's height; its lowest row is the field's upper wall.
const LINE: i32 = CONTENT.h - FIELD_H;
const FIELD: Rect = Rect::new(0, CONTENT.y + LINE, FIELD_W, FIELD_H);
/// Notices stand below the bricks and above the paddle.
const NOTICE: i32 = FIELD.y + 184;
/// A life in the score line.
const LIFE: i32 = 10;

pub fn view(ui: &mut Ui<'_>, t: &mut Table<'_>) -> Option<Ask> {
    let (live, s) = (t.is_live(), t.s);
    let Session::Bricks(g) = &mut t.shelf.session else { return None };
    if live {
        drop_keys(ui);
        t.hand.down = touch(ui, g, t.hand.down);
    }
    if ui.drawing() {
        line(&mut ui.c, g, t.s);
        ui.c.clipped(FIELD, |c| c.shifted(FIELD.x, FIELD.y, |c| field(c, g, s.bricks_signs)));
    }
    let (phase, level, fresh) = (g.phase(), g.level(), g.score() == 0 && g.level() == 1);
    if t.shelf.finish().is_some() {
        let [a, b] = t.verdict();
        notice(ui, NOTICE, s.game_over, [&a, &b]);
        return idle_bar(ui, t);
    }
    if t.paused {
        say_paused(ui, t, NOTICE);
        let on = tap_to_go_on(ui, t);
        return idle_bar(ui, t).or(on);
    }
    match phase {
        Phase::Cleared => {
            let head: Str<32> = text!("{} {level} {}", s.blocks_level, s.bricks_cleared);
            notice(ui, NOTICE, &head, ["", ""]);
        }
        // Said once, before the first ball: later it would only be in the way.
        Phase::Serve if fresh => notice(ui, NOTICE, s.bricks_serve, s.bricks_serve_why),
        _ => {}
    }
    (ui.bar().left(s.game_pause) || ui.shortcut('p')).then_some(Ask::Pause)
}

/// Returns whether a finger leads the paddle.
fn touch(ui: &mut Ui<'_>, g: &mut Bricks, before: bool) -> bool {
    if let Some(hand_ui::Input::Touch(Gesture::Cancel | Gesture::PinchEnd)) = ui.input() {
        g.finger(None);
        return false;
    }
    let Some(gesture) = ui.gesture(CONTENT) else { return before };
    ui.take();
    if let Gesture::Down(p) | Gesture::Hold(p) | Gesture::Drag { at: p, .. } = gesture {
        g.finger(Some(p.x));
        return true;
    }
    g.finger(None);
    if let Gesture::Tap(_) | Gesture::Lift(_) = gesture {
        g.input(Input::Press(Button::Ok));
        g.input(Input::Release(Button::Ok));
    }
    false
}

/// Whether a picture follows without a hand: a ball that waits on the paddle
/// needs none.
pub fn moves(g: &Bricks) -> bool {
    g.phase() != Phase::Serve
}

fn line(c: &mut Canvas<'_>, g: &Bricks, s: &crate::strings::Strings) {
    let y = CONTENT.y;
    c.fill(Rect::new(0, y + LINE - 1, CONTENT.w, 1), Ink::Black);
    let x = c.label(6, y + 5, 226, s.game_score, &UI, Ink::Black) + UI.width(" ");
    let end = c.label(x, y + 5, 232 - x, &grouped(g.score()), &UI_BOLD, Ink::Black);
    let level: Str<16> = text!("{} {}", s.blocks_level, g.level());
    let middle = 134.max(end + 8 + c.face(&UI).width(&level) / 2);
    c.label_centre(middle, y + 5, 208, &level, &UI, Ink::Black);
    // The lives as balls: that is what one loses.
    let (mut x, mut n) = (CONTENT.w - 5, i32::from(g.lives()));
    if n > 5 {
        x = c.label_right(x, y + 5, x - 8, &text!("{n}") as &Str<8>, &UI_BOLD, Ink::Black) - 3;
        n = 1;
    }
    for i in 0..n {
        c.disc(Rect::new(x - LIFE - (LIFE + 2) * i, y + 5, LIFE, LIFE), Ink::Black);
    }
}

/// The field, from its own upper left corner.
fn field(c: &mut Canvas<'_>, g: &Bricks, signs: [&str; 5]) {
    c.fill(Rect::new(0, 0, FIELD_W, FIELD_H), Ink::White);
    for row in 0..ROWS {
        for col in 0..COLS {
            let (x, y) = (BRICKS_X + col as i32 * BRICK_W + 1, BRICKS_Y + row as i32 * BRICK_H + 1);
            brick(c, Rect::new(x, y, BRICK_W - 1, BRICK_H - 1), g.cell(row, col));
        }
    }
    for cap in g.capsules() {
        if let Some(p) = cap.power() {
            let r = Rect::new(i32::from(cap.x), cap.y / ONE, CAP_W, CAP_H);
            c.round(r, 5, Ink::Black);
            let i = Power::ALL.iter().position(|q| *q == p).unwrap_or(0);
            c.label_centre(r.x + r.w / 2, r.y + 2, 60, signs[i], &SMALL_BOLD, Ink::White);
        }
    }
    let (x, w) = g.paddle();
    let paddle = Rect::new(x / ONE, PADDLE_Y, i32::from(w), PADDLE_H);
    c.round(paddle, PADDLE_H / 2, Ink::Black);
    // While it catches, its middle is open and closes as the time runs out.
    if g.catching() > 0 {
        let left = (paddle.w - 8) * i32::from(g.catching()) / i32::from(CATCH_STEPS);
        c.fill(Rect::new(paddle.x + (paddle.w - left) / 2, paddle.y + 2, left, PADDLE_H - 4), Ink::White);
    }
    for b in g.balls().iter().filter(|b| b.live()) {
        let (x, y) = b.px();
        c.disc(Rect::new(i32::from(x), i32::from(y), BALL, BALL), Ink::Black);
    }
}

/// The darker, the more hits it takes; hatched if it never breaks.
fn brick(c: &mut Canvas<'_>, r: Rect, cell: u8) {
    let fill = match hits_left(cell) {
        0 => return,
        1 => None,
        2 => Some(Fill::P50),
        SOLID => Some(Fill::Hatch),
        _ => {
            c.fill(r, Ink::Black);
            return;
        }
    };
    let edge = if cell == SOLID { 2 } else { 1 };
    c.frame(r, edge, Ink::Black);
    if let Some(f) = fill {
        c.pattern(r.inset(edge), f);
    }
}
