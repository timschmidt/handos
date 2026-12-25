//! Bricks: a line with the score, and the field below it.

use super::{Ask, drop_game_keys, grouped, notice};
use crate::bricks::{
    BALL, BRICK_H, BRICK_W, BRICKS_X, BRICKS_Y, Bricks, CAP_H, CAP_W, CATCH_STEPS, COLS, FIELD_H, FIELD_W, ONE,
    PADDLE_H, PADDLE_Y, Phase, Power, ROWS, SOLID, hits_left,
};
use crate::{Button, Input};
use hand_ui::font::{SMALL_BOLD, UI, UI_BOLD};
use hand_ui::{CONTENT, Canvas, Fill, Gesture, Ink, Rect, Str, Ui};

/// The score line's height; its lowest row is the field's upper wall.
const LINE: i32 = CONTENT.h - FIELD_H;
const FIELD: Rect = Rect::new(0, CONTENT.y + LINE, FIELD_W, FIELD_H);
/// Notices stand below the bricks and above the paddle.
const NOTICE: i32 = FIELD.y + 168;

/// The game with its command bar. The paddle follows a finger on the field; a
/// tap launches the ball. `best` is the best score so far, `paused` whether the
/// app holds the clock.
pub fn bricks(ui: &mut Ui<'_>, g: &mut Bricks, best: u32, paused: bool) -> Option<Ask> {
    let mut ask = None;
    if g.ended() || paused {
        g.release_all();
        if ui.touched(FIELD).clicked && paused {
            ask = Some(Ask::Pause);
        }
    } else {
        drop_game_keys(ui);
        touch(ui, g);
    }
    if ui.drawing() {
        line(&mut ui.c, g, best);
        ui.c.clipped(FIELD, |c| c.shifted(FIELD.x, FIELD.y, |c| field(c, g)));
        say(ui, g, paused);
    }
    let over = g.ended();
    let mut bar = ui.bar();
    if bar.left(if over { hand_ui::Button::new("New").enter() } else { "New".into() }) {
        ask = Some(Ask::NewGame);
    }
    if !over && bar.left(hand_ui::Button::new("Pause").on(paused)) {
        ask = Some(Ask::Pause);
    }
    if bar.right("Scores") {
        ask = Some(Ask::Scores);
    }
    if ui.shortcut('n') {
        ask = Some(Ask::NewGame);
    } else if !over && ui.shortcut('p') {
        ask = Some(Ask::Pause);
    }
    ask
}

fn touch(ui: &mut Ui<'_>, g: &mut Bricks) {
    if let Some(hand_ui::Input::Touch(Gesture::Cancel | Gesture::PinchEnd)) = ui.input() {
        g.finger(None);
        return;
    }
    let Some(gesture) = ui.gesture(FIELD) else { return };
    match gesture {
        Gesture::Down(p) | Gesture::Hold(p) | Gesture::Drag { at: p, .. } => g.finger(Some(p.x)),
        Gesture::Tap(_) | Gesture::Lift(_) => {
            g.finger(None);
            g.input(Input::Press(Button::Ok));
            g.input(Input::Release(Button::Ok));
        }
        _ => g.finger(None),
    }
    ui.take();
}

fn line(c: &mut Canvas<'_>, g: &Bricks, best: u32) {
    let y = CONTENT.y;
    c.fill(Rect::new(0, y, CONTENT.w, LINE - 1), Ink::White);
    c.fill(Rect::new(0, y + LINE - 1, CONTENT.w, 1), Ink::Black);
    let x = c.text(6, y + 5, "Score ", &UI, Ink::Black);
    let _ = c.text(x, y + 5, &grouped(g.score()), &UI_BOLD, Ink::Black);
    // The lives as balls: that is what one loses.
    let mut x = CONTENT.w - 6;
    if g.lives() > 5 {
        x = c.text_right(x, y + 5, &Str::<8>::format(format_args!("{}", g.lives())), &UI_BOLD, Ink::Black) - 11;
        c.disc(Rect::new(x, y + 6, BALL, BALL), Ink::Black);
    } else {
        for _ in 0..g.lives() {
            x -= BALL;
            c.disc(Rect::new(x, y + 6, BALL, BALL), Ink::Black);
            x -= 3;
        }
    }
    let text = if g.ended() {
        Str::<24>::format(format_args!("Best {}", grouped(best.max(g.score()))))
    } else {
        Str::format(format_args!("Level {}", g.level()))
    };
    c.text_centre(134, y + 5, &text, &UI, Ink::Black);
}

/// The field, from its own upper left corner.
fn field(c: &mut Canvas<'_>, g: &Bricks) {
    c.fill(Rect::new(0, 0, FIELD_W, FIELD_H), Ink::White);
    for row in 0..ROWS {
        for col in 0..COLS {
            let r = Rect::new(
                BRICKS_X + col as i32 * BRICK_W + 1,
                BRICKS_Y + row as i32 * BRICK_H + 1,
                BRICK_W - 1,
                BRICK_H - 1,
            );
            brick(c, r, g.cell(row, col));
        }
    }
    for cap in g.capsules() {
        if let Some(p) = cap.power() {
            capsule(c, Rect::new(i32::from(cap.x), cap.y / ONE, CAP_W, CAP_H), p);
        }
    }
    let (x, w) = g.paddle();
    let paddle = Rect::new(x / ONE, PADDLE_Y, i32::from(w), PADDLE_H);
    c.round(paddle, PADDLE_H, Ink::Black);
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
    c.frame(r, if cell == SOLID { 2 } else { 1 }, Ink::Black);
    if let Some(f) = fill {
        c.pattern(r.inset(if cell == SOLID { 2 } else { 1 }), f);
    }
}

fn capsule(c: &mut Canvas<'_>, r: Rect, p: Power) {
    let sign = match p {
        Power::Wide => "W",
        Power::Slow => "S",
        Power::Split => "3",
        Power::Catch => "C",
        Power::Life => "+",
    };
    c.round(r, 5, Ink::Black);
    c.text_centre(r.x + r.w / 2, r.y + 1, sign, &SMALL_BOLD, Ink::White);
}

fn say(ui: &mut Ui<'_>, g: &Bricks, paused: bool) {
    let text: Str<32>;
    let (head, lines) = match g.phase() {
        Phase::Over => {
            text = Str::format(format_args!("{} points, level {}", grouped(g.score()), g.level()));
            ("Game over", [text.as_str(), ""])
        }
        _ if paused => ("Paused", ["Tap or press P to go on", ""]),
        Phase::Cleared => {
            text = Str::format(format_args!("Level {} cleared", g.level()));
            (text.as_str(), ["", ""])
        }
        // Said once, before the first ball: later it would only be in the way.
        Phase::Serve if g.score() == 0 && g.steps() < 1200 => {
            ("Tap to launch", ["Slide to move the paddle", "Keys: S F and Enter"])
        }
        _ => return,
    };
    notice(ui, NOTICE, head, lines);
}
