//! 4096, as `74-game` has it.

use super::grouped;
use super::pad::pressed;
use super::play::{Ask, FIELD, Table, idle_bar, notice};
use hand_games::tiles::{Dir, Phase};
use hand_games::{Button, Input, Session};
use hand_ui::font::{Font, HEAD, NUM26, SMALL_BOLD, UI_BOLD};
use hand_ui::{Canvas, Fill, Gesture, Ink, Rect, Str, Ui, text};

/// A finger that goes this far means a direction, however slowly.
const SLIDE: i32 = 20;
const BOARD_Y: i32 = 72;

pub fn view(ui: &mut Ui<'_>, t: &mut Table<'_>) -> Option<Ask> {
    let (live, best) = (t.is_live(), t.best());
    let Session::Tiles(g) = &mut t.shelf.session else { return None };
    let mut undo = false;
    if live && g.phase() == Phase::Playing {
        if let Some(b) = pressed(ui)
            && b != Button::Ok
        {
            g.input(Input::Press(b));
        }
        if let Some(d) = slide(ui) {
            g.slide(d);
        }
    }
    if ui.drawing() {
        let score = g.score();
        ui.c.label(8, 32, 224, t.s.game_score, &SMALL_BOLD, Ink::Black);
        ui.c.text(8, 45, &grouped(score), &NUM26, Ink::Black);
        ui.c.label_right(232, 32, 224, t.s.game_best_word, &SMALL_BOLD, Ink::Black);
        ui.c.text_right(232, 45, &grouped(best.max(score)), &NUM26, Ink::Black);
        for y in 0..g.n() {
            for x in 0..g.n() {
                tile(&mut ui.c, g.n(), (x, y), g.at(x, y));
            }
        }
    }
    let phase = g.phase();
    let s = t.s;
    if t.shelf.finish().is_some() {
        let [a, b] = t.verdict();
        notice(ui, 176, s.game_over, [&a, &b]);
        return idle_bar(ui, t);
    }
    if phase == Phase::Won {
        notice(ui, 176, s.tiles_done, [s.tiles_done_why, ""]);
        let on = ui.touched(FIELD).clicked;
        let ask = idle_bar(ui, t);
        if (on || ask == Some(Ask::Pause))
            && let Session::Tiles(g) = &mut t.shelf.session
        {
            g.keep_going();
            return None;
        }
        return ask;
    }
    let mut bar = ui.bar();
    if bar.left(s.new) {
        return Some(Ask::New);
    }
    undo |= bar.left(s.undo);
    if bar.right(s.game_scores) {
        return Some(Ask::Scores);
    }
    undo |= ui.shortcut('u');
    if undo
        && let Session::Tiles(g) = &mut t.shelf.session
        && !g.undo()
    {
        ui.say(s.game_undo_none);
    }
    ui.shortcut('n').then_some(Ask::New)
}

fn slide(ui: &mut Ui<'_>) -> Option<Dir> {
    let Some(Gesture::Drop { from, at, .. }) = ui.gesture(FIELD) else { return None };
    ui.take();
    let (dx, dy) = (at.x - from.x, at.y - from.y);
    if dx.abs().max(dy.abs()) < SLIDE {
        return None;
    }
    Some(match (dx.abs() > dy.abs(), dx > 0, dy > 0) {
        (true, true, _) => Dir::Right,
        (true, false, _) => Dir::Left,
        (false, _, true) => Dir::Down,
        (false, _, false) => Dir::Up,
    })
}

/// Its place and size on a board of `n` by `n`.
fn place(n: usize, (x, y): (usize, usize)) -> Rect {
    let (px, py, gap) = match n {
        4 => (54, 53, 4),
        5 => (43, 42, 3),
        _ => (36, 35, 3),
    };
    let left = (240 - (n as i32 * px - gap)) / 2 + i32::from(n == 4) - 1;
    Rect::new(left + x as i32 * px, BOARD_Y + y as i32 * py, px - gap, py - gap)
}

fn tile(c: &mut Canvas<'_>, n: usize, at: (usize, usize), exp: u8) {
    let r = place(n, at);
    if exp == 0 {
        c.pattern(r, Fill::P12);
        return;
    }
    let dark = exp >= 7;
    let paper = if dark { Ink::Black } else { Ink::White };
    c.card(r, 5, if exp >= 4 { 2 } else { 1 }, Ink::Black, paper);
    let v: Str<16> = if exp < 20 { text!("{}", 1u32 << exp) } else { text!("{}M", 1u32 << (exp - 20).min(31)) };
    // The first that fits, and a height at which it stands in the middle.
    let faces: [(&Font, i32); 4] = [(&NUM26, 17), (&HEAD, 17), (&UI_BOLD, 9), (&SMALL_BOLD, 8)];
    let (face, h) = faces.into_iter().find(|(f, _)| f.width(&v) <= r.w - 5).unwrap_or(faces[3]);
    c.text_centre(r.x + r.w / 2, r.y + (r.h - h) / 2, &v, face, paper.flip());
}
