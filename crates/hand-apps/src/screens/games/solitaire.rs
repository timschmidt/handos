//! `74b-solitaire`: the table, with cards large enough to be read and hit.

use super::grouped;
use super::pad::pressed;
use super::play::{Ask, FIELD, Hand, Table, bar_number, idle_bar, notice};
use hand_games::solitaire::{
    Board, CARDS, Card, FOUNDATION, STOCK, Scoring, Solitaire, TABLEAU, WASTE, is_foundation, is_tableau, rank,
    suit as suit_of,
};
use hand_games::{Button, Input, Session};
use hand_ui::font::UI_BOLD;
use hand_ui::tokens::layout::RADIUS;
use hand_ui::{BAR_TOP, CONTENT, Canvas, Fill, Gesture, Ink, Point, Rect, Str, Ui, text};

const W: i32 = 32;
const H: i32 = 42;
const PITCH: i32 = 34;
const TOP: i32 = CONTENT.y + 4;
const TABLE: i32 = CONTENT.y + 52;
/// Closed cards show this much, open ones at most [`OPEN`].
const CLOSED: i32 = 5;
const OPEN: i32 = 16;
/// Between the cards of the waste.
const FAN: i32 = 13;
const RANKS: [&str; 13] = ["A", "2", "3", "4", "5", "6", "7", "8", "9", "10", "J", "Q", "K"];

/// Nine rows of nine pixels, in the order of the cards: black suits are solid,
/// red ones outlined, so that nobody has to tell a heart from a spade by shape.
const SUITS: [[u16; 9]; 4] = [
    [0x010, 0x038, 0x07C, 0x0FE, 0x1FF, 0x1FF, 0x0D6, 0x010, 0x038],
    [0x0C6, 0x129, 0x111, 0x101, 0x101, 0x082, 0x044, 0x028, 0x010],
    [0x038, 0x038, 0x038, 0x0D6, 0x1FF, 0x1FF, 0x0D6, 0x010, 0x038],
    [0x010, 0x028, 0x044, 0x082, 0x101, 0x082, 0x044, 0x028, 0x010],
];

/// A suit's sign, `k` times nine pixels large.
pub fn suit(c: &mut Canvas<'_>, x: i32, y: i32, suit: u8, k: i32, ink: Ink) {
    for (j, row) in SUITS[usize::from(suit & 3)].iter().enumerate() {
        for i in (0..9).filter(|i| row >> (8 - i) & 1 != 0) {
            c.fill(Rect::new(x + i * k, y + j as i32 * k, k, k), ink);
        }
    }
}

pub fn view(ui: &mut Ui<'_>, t: &mut Table<'_>) -> Option<Ask> {
    let (live, s) = (t.is_live(), t.s);
    let Session::Solitaire(g) = &mut t.shelf.session else { return None };
    if live {
        keys(ui, g);
        if touch(ui, g, t.hand) == Some(false) {
            ui.say(s.solitaire_no_place);
        }
    }
    let stuck = !g.won() && g.stuck();
    if ui.drawing() {
        table(ui, g, t.hand);
        if stuck {
            notice(ui, 226, s.solitaire_stuck, [s.solitaire_stuck_why, ""]);
        }
    }
    let count: Str<16> = if g.config().scoring == Scoring::None {
        text!("{}/{CARDS}", g.board().on_foundations())
    } else {
        grouped(g.score().max(0).unsigned_abs())
    };
    if t.shelf.finish().is_some() {
        let [a, b] = t.verdict();
        notice(ui, 176, s.solitaire_won, [&a, &b]);
        return idle_bar(ui, t);
    }
    let mut bar = ui.bar();
    if bar.left(s.new) {
        return Some(Ask::New);
    }
    let undo = bar.left(s.undo);
    let collect = bar.left(s.solitaire_collect);
    bar_number(ui, &count);
    let Session::Solitaire(g) = &mut t.shelf.session else { return None };
    if (undo || ui.shortcut('u')) && !g.undo() {
        ui.say(s.game_undo_none);
    }
    if (collect || ui.shortcut('c')) && !g.collect() {
        ui.say(s.solitaire_none_up);
    }
    ui.shortcut('n').then_some(Ask::New)
}

fn keys(ui: &mut Ui<'_>, g: &mut Solitaire) {
    if ui.shortcut(' ') {
        g.drop_held();
        g.draw();
    } else if let Some(b) = pressed(ui) {
        g.input(Input::Press(b));
        if b == Button::Ok {
            g.input(Input::Release(b));
        }
    }
}

// -- where things lie ---------------------------------------------------------

fn column_x(i: u8) -> i32 {
    1 + i32::from(i) * PITCH
}

/// How far the open cards of a column stand apart.
fn open_step(b: &Board, p: u8) -> i32 {
    let (down, up) = (b.down(p) as i32, b.face_up(p) as i32);
    let room = BAR_TOP - 4 - TABLE - H - CLOSED * down;
    OPEN.min(room / (up - 1).max(1))
}

/// Cards of the waste that lie side by side.
fn fan(g: &Solitaire) -> usize {
    let most = if g.config().draw == 1 { 1 } else { 3 };
    g.board().len(WASTE).min(most)
}

/// Where the upper `n` cards of a pile lie.
fn spot(g: &Solitaire, p: u8, n: usize) -> Rect {
    let b = g.board();
    if !is_tableau(p) {
        let x = match p {
            STOCK => column_x(0),
            WASTE => column_x(1) + FAN * (fan(g) as i32 - 1).max(0),
            f => column_x(f - FOUNDATION + 3),
        };
        return Rect::new(x, TOP, W, H);
    }
    let step = open_step(b, p);
    let below = b.face_up(p).saturating_sub(n) as i32;
    let y = TABLE + CLOSED * b.down(p) as i32 + step * below;
    Rect::new(column_x(p - TABLEAU), y, W, H + step * (n as i32 - 1).max(0))
}

/// The pile at a point, and how many cards from there to its end.
fn pile_at(g: &Solitaire, at: Point) -> (u8, u8) {
    let col = ((at.x - 1) / PITCH).clamp(0, 6) as u8;
    if at.y < TABLE - 3 {
        let p = match col {
            0 => STOCK,
            1 | 2 => WASTE,
            c => FOUNDATION + c - 3,
        };
        return (p, 1);
    }
    let p = TABLEAU + col;
    let up = g.board().face_up(p);
    // From the end, the first card that begins above the finger.
    let n = (1..=up).find(|n| spot(g, p, *n).y <= at.y).unwrap_or(up);
    (p, n as u8)
}

// -- touch --------------------------------------------------------------------

/// Whether a tap or a drop found a place, if it was one.
fn touch(ui: &mut Ui<'_>, g: &mut Solitaire, hand: &mut Hand) -> Option<bool> {
    if let Some(hand_ui::Input::Touch(Gesture::Cancel | Gesture::PinchEnd)) = ui.input() {
        (hand.from, hand.to) = (None, None);
        return None;
    }
    let gesture = ui.gesture(FIELD)?;
    match gesture {
        Gesture::Tap(p) | Gesture::Lift(p) => {
            ui.take();
            (hand.from, hand.to) = (None, None);
            g.drop_held();
            tap(g, pile_at(g, p))
        }
        Gesture::Drag { from, at, .. } => {
            ui.take();
            if hand.from.is_none() {
                g.drop_held();
                let (p, n) = pile_at(g, from);
                hand.from = (p != STOCK && g.board().face_up(p) > 0).then_some((p, n));
            }
            hand.to = hand.from.and_then(|(from, n)| target(g, from, n, at));
            None
        }
        Gesture::Drop { at, .. } => {
            ui.take();
            let (from, n) = hand.from.take()?;
            hand.to = None;
            // Back where it was: nobody meant anything.
            if pile_at(g, at).0 == from {
                return None;
            }
            Some(target(g, from, n, at).is_some_and(|to| g.try_move(from, to, usize::from(n))))
        }
        _ => None,
    }
}

/// Where cards from `from` would go if they were let go at a point.
fn target(g: &Solitaire, from: u8, n: u8, at: Point) -> Option<u8> {
    let b = g.board();
    let to = match pile_at(g, at).0 {
        // The four piles are near each other, and only one can be meant.
        p if is_foundation(p) && !is_foundation(from) => b.top(from).and_then(|c| b.foundation_for(c))?,
        p => p,
    };
    b.legal(from, to, n.into()).then_some(to)
}

/// Sends cards where they fit: up if possible, else onto another card, else
/// into an empty column.
fn tap(g: &mut Solitaire, (p, n): (u8, u8)) -> Option<bool> {
    if p == STOCK {
        g.draw();
        return None;
    }
    let (b, n) = (*g.board(), usize::from(n));
    if b.face_up(p) == 0 {
        return None;
    }
    let up = b.top(p).filter(|_| n == 1 && !is_foundation(p)).and_then(|c| b.foundation_for(c));
    let columns = || TABLEAU..TABLEAU + 7;
    let to = up
        .or_else(|| columns().find(|to| b.len(*to) > 0 && b.legal(p, *to, n)))
        // A king that lies on the table already gains nothing by a move.
        .or_else(|| columns().find(|to| b.legal(p, *to, n) && !(is_tableau(p) && b.len(p) == n)));
    Some(to.is_some_and(|to| g.try_move(p, to, n)))
}

// -- drawing ------------------------------------------------------------------

fn table(ui: &mut Ui<'_>, g: &Solitaire, hand: &Hand) {
    let (b, by_keys) = (g.board(), ui.focus_shown());
    let c = &mut ui.c;
    if b.len(STOCK) > 0 {
        back(c, column_x(0), TOP);
    } else {
        empty(c, column_x(0), TOP);
        if b.can_draw(&g.config()) {
            // The waste can be turned over once more.
            c.ring(Rect::new(column_x(0) + 8, TOP + 13, 16, 16), 2, Ink::Black);
        }
    }
    empty(c, column_x(1), TOP);
    let (waste, n) = (b.pile(WASTE), fan(g));
    for (i, card) in waste[waste.len() - n..].iter().enumerate() {
        face(c, column_x(1) + FAN * i as i32, TOP, *card, true);
    }
    for p in FOUNDATION..TABLEAU {
        let x = spot(g, p, 1).x;
        match b.top(p) {
            Some(card) => face(c, x, TOP, card, true),
            None => {
                empty(c, x, TOP);
                c.text_centre(x + W / 2, TOP + 16, RANKS[0], &UI_BOLD, Ink::Black);
            }
        }
    }
    for p in TABLEAU..TABLEAU + 7 {
        let (x, down, step) = (column_x(p - TABLEAU), b.down(p), open_step(b, p));
        let pile = b.pile(p);
        if pile.is_empty() {
            empty(c, x, TABLE);
        }
        for i in 0..down {
            back(c, x, TABLE + CLOSED * i as i32);
        }
        for (i, card) in pile[down..].iter().enumerate() {
            let y = TABLE + CLOSED * down as i32 + step * i as i32;
            face(c, x, y, *card, down + i + 1 == pile.len());
        }
    }
    let held = hand.from.or(g.held());
    if let Some((p, n)) = held {
        c.invert(spot(g, p, n.into()).inset(1));
    }
    let (cur, n) = g.cursor();
    let mark = hand.to.map(|p| (p, 1)).or((by_keys && held.is_none_or(|h| h.0 != cur)).then_some((cur, n)));
    if let Some((p, n)) = mark {
        c.round_frame(spot(g, p, n.into()), RADIUS, 3, Ink::Black);
    }
}

fn empty(c: &mut Canvas<'_>, x: i32, y: i32) {
    c.card(Rect::new(x, y, W, H), RADIUS, 1, Ink::Black, Ink::White);
}

fn back(c: &mut Canvas<'_>, x: i32, y: i32) {
    empty(c, x, y);
    c.pattern(Rect::new(x, y, W, H).inset(3), Fill::P25);
}

/// A card; its large sign only where nothing lies on it.
fn face(c: &mut Canvas<'_>, x: i32, y: i32, card: Card, whole: bool) {
    empty(c, x, y);
    c.text(x + 3, y + 3, RANKS[usize::from(rank(card)).min(12)], &UI_BOLD, Ink::Black);
    suit(c, x + 20, y + 3, suit_of(card), 1, Ink::Black);
    if whole {
        suit(c, x + 7, y + 19, suit_of(card), 2, Ink::Black);
    }
}
