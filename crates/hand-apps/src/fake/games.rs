//! Games that were played before.

use super::Fake;
use crate::services::Games;
use hand_games::blocks::{self, Blocks, Piece, W};
use hand_games::bricks::{self, Bricks};
use hand_games::salvo::{self, Kind, Salvo};
use hand_games::scores::Outcome;
use hand_games::shelf::Game;
use hand_games::solitaire::{self, Board, Solitaire};
use hand_games::tiles::{self, Tiles};
use hand_games::{Button, Input, Session, Shelf};

/// The game in the packet's picture of [`Game::at`]`(i)`; 5 is 4096 at its end.
pub(crate) fn packet(i: usize) -> Session {
    match i {
        1 => Session::Solitaire(solitaire()),
        2 => Session::Blocks(blocks()),
        3 => Session::Bricks(bricks()),
        4 => Session::Salvo(salvo()),
        _ => {
            // As exponents.
            let mut cells = [1, 2, 0, 1, 4, 3, 2, 0, 6, 5, 3, 1, 8, 7, 5, 2];
            if i == 5 {
                (cells[2], cells[6], cells[7], cells[11]) = (3, 5, 2, 4);
            }
            Session::Tiles(Tiles::from_cells(tiles::Config::DEFAULT, 1, &cells).further(3268))
        }
    }
}

fn solitaire() -> Solitaire {
    /// What lies open in the columns, as `13 * suit + rank`.
    const OPEN: [&[u8]; 7] = [&[51, 11, 23], &[34, 46], &[5], &[9, 21, 7, 45], &[36, 48], &[17], &[29]];
    const DOWN: [u8; 7] = [0, 1, 2, 1, 3, 4, 6];
    /// The highest card of each suit that is up.
    const UP: [u8; 4] = [1, 15, 26, 41];
    const WASTE: u8 = 19;
    let shown =
        |c: &u8| OPEN.iter().any(|o| o.contains(c)) || UP.iter().any(|u| u / 13 == c / 13 && c <= u) || *c == WASTE;
    let mut rest = (0..52).filter(|c| !shown(c));
    let mut piles = [[0u8; 13]; solitaire::PILES];
    let mut lens = [0; solitaire::PILES];
    let mut put = |p: usize, c: u8| {
        piles[p][lens[p]] = c;
        lens[p] += 1;
    };
    for (i, up) in UP.into_iter().enumerate() {
        (up / 13 * 13..=up).for_each(|c| put(usize::from(solitaire::FOUNDATION) + i, c));
    }
    for (i, open) in OPEN.iter().enumerate() {
        let p = usize::from(solitaire::TABLEAU) + i;
        rest.by_ref().take(DOWN[i].into()).for_each(|c| put(p, c));
        open.iter().for_each(|c| put(p, *c));
    }
    rest.for_each(|c| put(usize::from(solitaire::STOCK), c));
    put(usize::from(solitaire::WASTE), WASTE);
    let piles: [&[u8]; solitaire::PILES] = core::array::from_fn(|i| &piles[i][..lens[i]]);
    let cfg = solitaire::Config::DEFAULT;
    match Board::from_piles(piles, DOWN, 0) {
        Some(b) => Solitaire::with_board(cfg, 1, true, b).further(31),
        None => Solitaire::new(cfg, 1),
    }
}

fn blocks() -> Blocks {
    const STACK: [&[u8; W]; 7] =
        [b"..........", b"#.........", b"##......##", b"###..#.###", b"####.#####", b"####.#####", b"#########."];
    const WANT: [Piece; 5] = [Piece::I, Piece::T, Piece::L, Piece::O, Piece::S];
    let rows = STACK.map(|r| r.map(|c| u8::from(c == b'#')));
    let new = |seed| Blocks::with_stack(blocks::Config::DEFAULT, seed, &rows);
    let fits = |g: &Blocks| {
        g.active().is_some_and(|a| a.piece == WANT[0]) && (1..WANT.len()).all(|k| g.next(k - 1) == Some(WANT[k]))
    };
    let mut g = (0..20_000).map(new).find(fits).unwrap_or_else(|| new(0));
    g.input(Input::Press(Button::Menu));
    g.release_all();
    g.further(12, 4260, 5)
}

fn bricks() -> Bricks {
    let mut g = Bricks::new(bricks::Config::DEFAULT, 1);
    g.goto_level(5);
    let mut g = g.further(5, 1240);
    g.set_paddle(96 * bricks::ONE);
    g.place_ball(0, 140 * bricks::ONE, 150 * bricks::ONE, 3, false, true);
    g
}

fn salvo() -> Salvo {
    const LAND: [(i32, i32); 8] =
        [(0, 60), (40, 66), (70, 52), (110, 110), (140, 118), (170, 74), (200, 58), (239, 64)];
    let mut heights = [0; salvo::VIEW_W as usize];
    for (x, h) in heights.iter_mut().enumerate() {
        let x = x as i32;
        let part = LAND.windows(2).find(|w| x <= w[1].0);
        *h = part.map_or(0, |w| w[0].1 + (w[1].1 - w[0].1) * (x - w[0].0) / (w[1].0 - w[0].0)) as u8;
    }
    let kinds = [Kind::Human, Kind::Easy, Kind::Easy, Kind::Easy];
    let mut g = Salvo::new(salvo::Config { kinds, width: 0, wind: 5, rounds: 3, ..salvo::Config::DEFAULT }, 1);
    g.set_heights(&heights);
    g.force_turn(0);
    for (i, x, angle, power, health) in [(0, 30, 60, 520, 100), (1, 208, 135, 500, 60)] {
        g.place(i, x);
        g.set_aim(i, angle, power);
        g.set_health(i, health);
    }
    g.set_wind(20);
    g.open_menu();
    g.choose(1);
    g
}

pub fn new() -> Shelf {
    let mut s = Shelf::new();
    let mut best = |game, rules, result, won, played: u32| {
        let o = Outcome { result, ranked: true, ..Outcome::default() };
        for i in 0..played {
            // The first game was the best one.
            let result = if i == 0 { result } else { 0 };
            s.pretend(game, &rules, Outcome { result, won: i < won, ..o });
        }
    };
    best(Game::Tiles, [0, 1, 1, 0, 0], 12_804, 2, 31);
    best(Game::Solitaire, [0; 5], 745, 18, 41);
    best(Game::Solitaire, [1, 1, 0, 1, 0], 610, 2, 12);
    best(Game::Blocks, [0; 5], 18_350, 0, 22);
    best(Game::Bricks, [1, 1, 0, 0, 1], 2310, 0, 9);
    // The one that counts the time: the less, the better.
    let time = Outcome { result: 402_000, ranked: true, won: true, lower_is_better: true, ..Outcome::default() };
    s.pretend(Game::Solitaire, &[0, 0, 1, 0, 0], time);
    for _ in 0..4 {
        s.pretend(Game::Solitaire, &[0, 0, 1, 0, 0], Outcome::default());
    }
    s.put(packet(0));
    s
}

impl Games for Fake {
    fn games(&self) -> &Shelf {
        &self.games
    }
    fn games_mut(&mut self) -> &mut Shelf {
        &mut self.games
    }
}
