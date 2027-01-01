//! What the Games app keeps: the one game in memory, the saved ones, the
//! rules for new ones, and the scores.
//!
//! Only one game is alive. Every other lies here as it would in the flash, so
//! that opening one never waits for the flash, and whoever has a store for
//! them writes when nothing moves: [`Shelf::next_news`] names what changed,
//! [`Shelf::out`] gives its bytes, [`Shelf::load`] takes them back after a
//! restart. A game changes its bytes only when it is put away, not with every
//! move: see [`Shelf::keep`] and [`Shelf::keep_at_times`].

use crate::save::Reader;
use crate::{
    Session, blocks, bricks, id, salvo,
    scores::{Outcome, Record, Scores},
    solitaire, steps_to_ms, tiles,
};

/// The games in the order of the app's list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Game {
    Tiles,
    Solitaire,
    Blocks,
    Bricks,
    Salvo,
}

/// Rows of rules that a game has at most.
pub const ROWS: usize = 5;
/// The choice in each row; rows that a game does not have are 0.
pub type Rules = [u8; ROWS];

/// While somebody plays, the game is put away this often, ms: what a power
/// cut can cost.
pub const KEEP_MS: u64 = 5 * 60_000;

impl Game {
    pub const ALL: [Game; 5] = [Game::Tiles, Game::Solitaire, Game::Blocks, Game::Bricks, Game::Salvo];

    #[must_use]
    pub const fn id(self) -> u8 {
        match self {
            Game::Tiles => id::TILES,
            Game::Solitaire => id::SOLITAIRE,
            Game::Blocks => id::BLOCKS,
            Game::Bricks => id::BRICKS,
            Game::Salvo => id::SALVO,
        }
    }

    /// The game with this place in [`Game::ALL`]; the first for any other.
    #[must_use]
    pub fn at(i: usize) -> Game {
        Self::ALL.get(i).copied().unwrap_or(Game::Tiles)
    }

    /// How many choices each row of its rules has.
    #[must_use]
    pub const fn choices(self) -> Rules {
        match self {
            // Board, goal, undo.
            Game::Tiles => [3, 4, 4, 0, 0],
            // Cards at a time, passes, what counts, deals, safe cards.
            Game::Solitaire => [2, 3, 2, 2, 2],
            // Kind, first level, hold.
            Game::Blocks => [3, 5, 2, 0, 0],
            // Ball, paddle, lives, extras, how fast keys move the paddle.
            Game::Bricks => [3, 3, 3, 2, 3],
            // Opponent, rounds, wind, land, weapons.
            Game::Salvo => [5, 3, 3, 6, 2],
        }
    }

    /// The rows without which two results can be compared all the same.
    const fn aside(self) -> &'static [usize] {
        match self {
            Game::Solitaire | Game::Bricks => &[4],
            Game::Blocks => &[1],
            Game::Salvo => &[3],
            Game::Tiles => &[],
        }
    }

    const fn first(self) -> Rules {
        match self {
            Game::Tiles => [0, 1, 1, 0, 0],
            Game::Solitaire | Game::Blocks => [0; ROWS],
            Game::Bricks => [1, 1, 0, 0, 1],
            Game::Salvo => [1, 1, 1, 0, 0],
        }
    }

    /// The table's number for results under these rules: three bits a row, 7
    /// for one that does not matter.
    #[must_use]
    pub fn variant(self, r: &Rules) -> u16 {
        let choices = self.choices();
        (0..ROWS).fold(0, |v, i| {
            let c = if choices[i] == 0 || self.aside().contains(&i) { 7 } else { r[i].min(6) };
            v | u16::from(c) << (3 * i)
        })
    }

    /// The choice in each row that such a number stands for.
    #[must_use]
    pub fn rules_of(self, variant: u16) -> [Option<u8>; ROWS] {
        let choices = self.choices();
        core::array::from_fn(|i| Some((variant >> (3 * i) & 7) as u8).filter(|c| *c < choices[i]))
    }

    fn sanitised(self, r: Rules) -> Rules {
        let (choices, first) = (self.choices(), self.first());
        core::array::from_fn(|i| if r[i] < choices[i] { r[i] } else { first[i] })
    }
}

fn tiles_like(r: &Rules) -> tiles::Config {
    tiles::Config { size: 4 + r[0], goal: [11, 12, 13, 0][usize::from(r[1] & 3)], undo: r[2], ..tiles::Config::DEFAULT }
        .sanitised()
}

fn solitaire_like(r: &Rules) -> solitaire::Config {
    solitaire::Config {
        draw: if r[0] == 1 { 3 } else { 1 },
        passes: match r[1] {
            1 => 3,
            2 => 1,
            _ => 0,
        },
        scoring: if r[2] == 1 { solitaire::Scoring::None } else { solitaire::Scoring::Standard },
        winnable: r[3] == 0,
        auto_move: r[4] == 0,
        auto_complete: true,
    }
}

fn blocks_like(r: &Rules) -> blocks::Config {
    blocks::Config {
        mode: blocks::Mode::from_u8(r[0]).unwrap_or_default(),
        start_level: [1, 3, 5, 8, 11].get(usize::from(r[1])).copied().unwrap_or(1),
        hold: r[2] == 0,
        ..blocks::Config::DEFAULT
    }
}

fn bricks_like(r: &Rules) -> bricks::Config {
    bricks::Config {
        speed: r[0],
        paddle: 2 - r[1].min(2),
        lives: 3 + 2 * r[2].min(2),
        powerups: r[3] == 0,
        sens: r[4],
        ..bricks::Config::DEFAULT
    }
}

fn salvo_like(r: &Rules) -> salvo::Config {
    let kind = [salvo::Kind::Novice, salvo::Kind::Easy, salvo::Kind::Hard, salvo::Kind::Expert, salvo::Kind::Human]
        [usize::from(r[0].min(4))];
    salvo::Config {
        kinds: [salvo::Kind::Human, kind, kind, kind],
        rounds: 1 + 2 * r[1].min(2),
        wind: [0, 5, 12][usize::from(r[2].min(2))],
        style: salvo::Style::from_u8(r[3]).unwrap_or_default(),
        // As wide as the screen: e-paper cannot follow a shell through a
        // wider world, every step would change all of the ground.
        width: 0,
        full_set: r[4] == 0,
        shop: r[4] == 0,
        ..salvo::Config::DEFAULT
    }
}

/// How far a game has come.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Progress {
    Points(u32),
    /// Cards on their piles.
    Cards(u32),
    /// The round that is played, from 1.
    Round(u32),
}

impl Session {
    /// Something was done that would be lost.
    #[must_use]
    pub fn begun(&self) -> bool {
        match self {
            Session::None => false,
            Session::Blocks(g) => g.pieces() > 0,
            Session::Tiles(g) => g.moves() > 0 || g.score() > 0,
            Session::Solitaire(g) => g.moves() > 0,
            Session::Salvo(g) => g.round() > 0 || g.tanks().iter().any(|t| t.last_weapon != u8::MAX),
            Session::Bricks(g) => g.score() > 0,
        }
    }

    /// Nothing can be done in it any more. A game of Solitaire without a move
    /// left is not over: moves can be taken back.
    #[must_use]
    pub fn over(&self) -> bool {
        match self {
            Session::Solitaire(g) => g.won(),
            g => !matches!(g, Session::None) && !g.in_progress(),
        }
    }

    fn progress(&self) -> Option<Progress> {
        Some(match self {
            Session::None => return None,
            Session::Blocks(g) => Progress::Points(g.score()),
            Session::Tiles(g) => Progress::Points(g.score()),
            Session::Bricks(g) => Progress::Points(g.score()),
            Session::Solitaire(g) => Progress::Cards(g.board().on_foundations()),
            Session::Salvo(g) => Progress::Round(u32::from(g.round()) + 1),
        })
    }

    /// The result as it stands, also of a game that is given up.
    #[must_use]
    pub fn outcome(&self) -> Outcome {
        let points = |result, won| Outcome { result, won, ranked: true, ..Outcome::default() };
        let time = |steps, won| Outcome {
            result: steps_to_ms(steps),
            won,
            ranked: won,
            lower_is_better: true,
            ..Outcome::default()
        };
        match self {
            Session::None => Outcome::default(),
            Session::Blocks(g) => {
                let done = g.phase() == blocks::Phase::Done;
                match g.config().mode {
                    blocks::Mode::Lines40 => time(g.steps(), done),
                    // The score of two minutes that were not played is none.
                    blocks::Mode::Attack => Outcome { ranked: done, ..points(g.score(), done) },
                    blocks::Mode::Endless => points(g.score(), false),
                }
            }
            Session::Tiles(g) => points(g.score(), g.goal_reached()),
            Session::Solitaire(g) if g.config().scoring == solitaire::Scoring::None => time(g.steps(), g.won()),
            Session::Solitaire(g) => points(g.score().max(0).unsigned_abs(), g.won()),
            Session::Salvo(g) => {
                let (best, leads) = g.human_result().unwrap_or_default();
                // Of two people one always wins.
                let alone = g.config().humans() == 1;
                Outcome { ranked: g.ended(), ..points(u32::from(best.max(0).unsigned_abs()), leads && alone) }
            }
            Session::Bricks(g) => points(g.score(), false),
        }
    }
}

/// How a game ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Finish {
    pub outcome: Outcome,
    /// No game under these rules was better.
    pub new_best: bool,
}

/// What a store keeps: the games by their place in [`Game::ALL`], then the
/// table of scores and the rules.
pub const PARTS: u8 = 7;
const SCORES: u8 = 5;
const RULES: u8 = 6;
const GAMES: usize = Game::ALL.len();
/// The most bytes that a part has. A world of Salvo would need more if it were
/// wider than the screen, which no rule here makes it.
pub const SLOT: usize = 512;

/// See the [module's](self) description. Some 5 KB: it belongs into slow
/// memory, and is made there.
#[derive(Debug)]
pub struct Shelf {
    pub session: Session,
    scores: Scores,
    /// For new games, and of the game in memory.
    rules: [Rules; GAMES],
    mine: Rules,
    finish: Option<Finish>,
    /// Each with its rules before it; without bytes there is no saved game.
    saves: [[u8; SLOT]; GAMES],
    lens: [u16; GAMES],
    progress: [Option<Progress>; GAMES],
    /// Bits by the number of a part.
    news: u8,
    scratch: [u8; SLOT],
    kept: u64,
}

impl Default for Shelf {
    fn default() -> Self {
        Self::new()
    }
}

impl Shelf {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            session: Session::None,
            scores: Scores::new(),
            rules: [
                Game::ALL[0].first(),
                Game::ALL[1].first(),
                Game::ALL[2].first(),
                Game::ALL[3].first(),
                Game::ALL[4].first(),
            ],
            mine: [0; ROWS],
            finish: None,
            saves: [[0; SLOT]; GAMES],
            lens: [0; GAMES],
            progress: [None; GAMES],
            news: 0,
            scratch: [0; SLOT],
            kept: 0,
        }
    }

    // -- playing --------------------------------------------------------------

    /// The game in memory.
    #[must_use]
    pub fn game(&self) -> Option<Game> {
        let id = self.session.game()?;
        Game::ALL.into_iter().find(|g| g.id() == id)
    }

    /// Brings a game into memory: the one that was left, or a new one. The one
    /// before it is put away.
    pub fn open(&mut self, game: Game, seed: u64) {
        if self.game() == Some(game) {
            return;
        }
        self.keep();
        if !self.take_out(game) {
            self.start(game, seed);
        }
    }

    /// A saved game into memory; false if there is none that can be read.
    fn take_out(&mut self, game: Game) -> bool {
        self.finish = None;
        let i = game as usize;
        let bytes = self.saves[i].get(..usize::from(self.lens[i])).unwrap_or(&[]);
        let Some((rules, save)) = bytes.split_first_chunk::<ROWS>() else { return false };
        self.mine = game.sanitised(*rules);
        self.session.decode_into(save, Some(game.id()))
    }

    /// A new game in place of the one in memory. That one counts as played if
    /// anything was done in it.
    pub fn restart(&mut self, seed: u64) {
        let Some(game) = self.game() else { return };
        if self.finish.is_none() && self.session.begun() {
            self.count(game);
        }
        self.start(game, seed);
        self.keep();
    }

    fn start(&mut self, game: Game, seed: u64) {
        let r = self.rules[game as usize];
        (self.mine, self.finish) = (r, None);
        match game {
            Game::Tiles => self.session = Session::Tiles(tiles::Tiles::new(tiles_like(&r), seed)),
            Game::Solitaire => {
                self.session = Session::Solitaire(solitaire::Solitaire::new(solitaire_like(&r), seed));
            }
            Game::Blocks => self.session = Session::Blocks(blocks::Blocks::new(blocks_like(&r), seed)),
            Game::Bricks => self.session = Session::Bricks(bricks::Bricks::new(bricks_like(&r), seed)),
            Game::Salvo => self.session.start_salvo(salvo_like(&r), seed),
        }
    }

    /// Another game in place of the one in memory, with the rules for new
    /// ones: for tests and pictures.
    pub fn put(&mut self, session: Session) {
        (self.session, self.finish) = (session, None);
        self.mine = self.game().map_or([0; ROWS], |g| self.rules[g as usize]);
    }

    fn count(&mut self, game: Game) -> Finish {
        let outcome = self.session.outcome();
        let new_best = self.scores.record(game.id(), game.variant(&self.mine), outcome);
        self.news |= 1 << SCORES;
        let f = Finish { outcome, new_best };
        self.finish = Some(f);
        f
    }

    /// Call it after everything that may have ended the game: counts the
    /// result, once. True if it ended now.
    pub fn settle(&mut self) -> bool {
        let Some(game) = self.game().filter(|_| self.finish.is_none() && self.session.over()) else { return false };
        self.count(game);
        // Nothing is left to go on with.
        self.keep();
        true
    }

    /// How the game in memory ended.
    #[must_use]
    pub fn finish(&self) -> Option<Finish> {
        self.finish
    }

    /// The best result under the rules of the game in memory: nothing yet, or
    /// a time that is better the lower it is.
    #[must_use]
    pub fn best(&self) -> Option<Record> {
        let game = self.game()?;
        self.scores.get(game.id(), game.variant(&self.mine)).copied().filter(|r| r.best > 0)
    }

    // -- the list, the rules and the scores -------------------------------------

    /// How far the game has come that Open would go on with.
    #[must_use]
    pub fn progress(&self, game: Game) -> Option<Progress> {
        if self.game() == Some(game) {
            let on = self.finish.is_none() && self.session.begun();
            return self.session.progress().filter(|_| on);
        }
        self.progress[game as usize]
    }

    #[must_use]
    pub fn rules(&self, game: Game) -> Rules {
        self.rules[game as usize]
    }

    /// A choice for the next new game. How a game is handled counts at once.
    pub fn set_rule(&mut self, game: Game, row: usize, choice: u8) {
        if game.choices().get(row).is_none_or(|n| choice >= *n) || self.rules[game as usize][row] == choice {
            return;
        }
        self.rules[game as usize][row] = choice;
        self.news |= 1 << RULES;
        match &mut self.session {
            Session::Solitaire(g) if (game, row) == (Game::Solitaire, 4) => g.set_assists(choice == 0, true),
            Session::Bricks(g) if (game, row) == (Game::Bricks, 4) => g.set_handling(choice),
            _ => return,
        }
        self.mine[row] = choice;
    }

    /// Results of a game, those under the present rules first.
    pub fn records(&self, game: Game) -> impl Iterator<Item = &Record> {
        let now = game.variant(&self.rules[game as usize]);
        let all = || self.scores.records().iter().filter(move |r| r.game == game.id());
        all().filter(move |r| r.variant == now).chain(all().filter(move |r| r.variant != now))
    }

    /// Forgets the results of a game.
    pub fn clear(&mut self, game: Game) {
        self.scores.clear(game.id());
        self.news |= 1 << SCORES;
    }

    /// Counts a result that was not played, for tests and pictures.
    pub fn pretend(&mut self, game: Game, rules: &Rules, o: Outcome) {
        self.scores.record(game.id(), game.variant(rules), o);
    }

    // -- the store --------------------------------------------------------------

    /// Writes the game in memory into its place, if it has changed. What is in
    /// the air in Salvo lands first.
    pub fn keep(&mut self) {
        let Some(game) = self.game() else { return };
        if let Session::Salvo(g) = &mut self.session {
            g.settle_now();
        }
        let i = game as usize;
        self.scratch[..ROWS].copy_from_slice(&self.mine);
        let on = self.finish.is_none() && self.session.begun() && !self.session.over();
        let n = if on { self.session.encode(&mut self.scratch[ROWS..]).map_or(0, |n| n + ROWS) } else { 0 };
        self.progress[i] = self.session.progress().filter(|_| n > 0);
        if self.scratch[..n] != self.saves[i][..usize::from(self.lens[i])] {
            self.saves[i][..n].copy_from_slice(&self.scratch[..n]);
            self.lens[i] = n as u16;
            self.news |= 1 << i;
        }
    }

    /// The same every [`KEEP_MS`] while somebody plays, `now` ms after the
    /// start, but not while something flies.
    pub fn keep_at_times(&mut self, now: u64) {
        let flies = matches!(&self.session, Session::Salvo(g)
            if matches!(g.phase(), salvo::Phase::Flight | salvo::Phase::Settle));
        if self.kept == 0 {
            self.kept = now;
        } else if now >= self.kept + KEEP_MS && !flies {
            self.kept = now;
            self.keep();
        }
    }

    /// The number of a part whose bytes changed, under [`PARTS`]. The scores
    /// come first: if the power goes after them, a game that is over may be
    /// there once more, and the other way round its result would be lost.
    #[must_use]
    pub fn next_news(&self) -> Option<u8> {
        core::iter::once(SCORES).chain(0..PARTS).find(|p| self.news & 1 << p != 0)
    }

    /// The part is stored as [`Shelf::out`] gave it.
    pub fn stored(&mut self, part: u8) {
        self.news &= !(1 << part.min(7));
    }

    /// The bytes of a part; none if there is nothing to keep.
    pub fn out(&mut self, part: u8) -> &[u8] {
        let n = match part {
            SCORES => self.scores.encode(&mut self.scratch).unwrap_or(0),
            RULES => {
                for (to, r) in self.scratch.as_chunks_mut().0.iter_mut().zip(&self.rules) {
                    *to = *r;
                }
                GAMES * ROWS
            }
            p => {
                let i = usize::from(p).min(GAMES - 1);
                return &self.saves[i][..usize::from(self.lens[i])];
            }
        };
        &self.scratch[..n]
    }

    /// The bytes of a part after a restart. What is damaged is as if it had
    /// never been.
    pub fn load(&mut self, part: u8, bytes: &[u8]) {
        match part {
            SCORES => {
                if let Some(s) = Scores::decode(bytes) {
                    self.scores = s;
                }
            }
            RULES => {
                let mut r = Reader::new(bytes);
                for (game, to) in Game::ALL.into_iter().zip(&mut self.rules) {
                    if let Some(rules) = r.array::<ROWS>() {
                        *to = game.sanitised(rules);
                    }
                }
            }
            p => {
                let (i, n) = (usize::from(p), bytes.len());
                if i >= GAMES || n > SLOT {
                    return;
                }
                self.saves[i][..n].copy_from_slice(bytes);
                self.lens[i] = n as u16;
                // Only a look, to say in the list how far it has come.
                let good = self.take_out(Game::at(i));
                self.progress[i] = self.session.progress().filter(|_| good);
                self.session = Session::None;
                if !good {
                    self.lens[i] = 0;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::{Button, Input, scores};
    use std::{boxed::Box, vec::Vec};

    fn shelf() -> Box<Shelf> {
        Box::new(Shelf::new())
    }

    /// Everything that changed goes into the store; how much that was.
    fn store(s: &mut Shelf, to: &mut [Vec<u8>; PARTS as usize]) -> usize {
        let mut n = 0;
        while let Some(p) = s.next_news() {
            to[usize::from(p)] = s.out(p).to_vec();
            n += to[usize::from(p)].len();
            s.stored(p);
        }
        n
    }

    fn again(from: &[Vec<u8>; PARTS as usize]) -> Box<Shelf> {
        let mut s = shelf();
        for (p, bytes) in from.iter().enumerate().filter(|b| !b.1.is_empty()) {
            s.load(p as u8, bytes);
        }
        assert_eq!(s.next_news(), None, "reading is no news");
        s
    }

    /// Something that counts as having played.
    fn play(s: &mut Shelf) {
        match &mut s.session {
            Session::Tiles(g) => {
                assert!(tiles::Dir::ALL.into_iter().any(|d| g.slide(d).is_some()));
            }
            Session::Solitaire(g) => assert!(g.draw()),
            Session::Blocks(g) => _ = g.drop_now(),
            Session::Bricks(g) => {
                g.input(Input::Press(Button::Ok));
                while g.score() == 0 {
                    let x = i32::from(g.balls()[0].px().0);
                    g.finger(Some(x));
                    g.step();
                }
            }
            Session::Salvo(g) => {
                g.input(Input::Press(Button::Ok));
                while g.phase() != salvo::Phase::Aim {
                    g.step();
                }
                g.shoot();
                // Until it is a person's turn: a computer that thinks begins
                // anew after a restart, with other numbers.
                while !matches!(g.phase(), salvo::Phase::Aim | salvo::Phase::RoundOver) {
                    g.step();
                }
            }
            Session::None => panic!(),
        }
    }

    #[test]
    fn a_result_is_stored_before_its_game_goes() {
        let mut s = shelf();
        s.open(Game::Tiles, 7);
        play(&mut s);
        s.keep();
        assert_eq!(s.next_news(), Some(Game::Tiles as u8));
        s.stored(Game::Tiles as u8);
        s.restart(8);
        assert_eq!(s.next_news(), Some(SCORES));
        s.stored(SCORES);
        assert_eq!(s.next_news(), Some(Game::Tiles as u8));
        assert!(s.out(Game::Tiles as u8).is_empty());
    }

    #[test]
    fn every_game_goes_on_after_a_restart() {
        let mut disk = core::array::from_fn(|_| Vec::new());
        let mut s = shelf();
        for g in Game::ALL {
            s.open(g, 7);
            assert_eq!(s.progress(g), None, "nothing done yet");
            play(&mut s);
            assert!(s.progress(g).is_some());
        }
        s.keep();
        store(&mut s, &mut disk);
        let mut t = again(&disk);
        for g in Game::ALL {
            assert_eq!(s.progress(g), t.progress(g));
            s.open(g, 1);
            t.open(g, 2);
            assert!(t.session.begun());
            assert_eq!(s.session, t.session, "{g:?}");
        }
        // Looking at them changed nothing.
        s.keep();
        assert_eq!(store(&mut s, &mut disk), 0);
    }

    #[test]
    fn a_game_that_nobody_played_is_not_stored() {
        let mut s = shelf();
        for g in Game::ALL {
            s.open(g, 7);
        }
        s.keep();
        assert_eq!(s.next_news(), None);
    }

    #[test]
    fn a_game_is_counted_once() {
        let mut disk = core::array::from_fn(|_| Vec::new());
        let mut s = shelf();
        s.open(Game::Blocks, 3);
        play(&mut s);
        s.keep();
        store(&mut s, &mut disk);
        assert!(!disk[Game::Blocks as usize].is_empty());
        assert!(!s.settle());
        while !s.session.over() {
            play(&mut s);
        }
        assert!(s.settle() && !s.settle());
        let f = s.finish().unwrap();
        assert!(f.new_best && f.outcome.result > 0);
        assert_eq!(s.best().unwrap().best, f.outcome.result);
        store(&mut s, &mut disk);
        assert!(disk[Game::Blocks as usize].is_empty(), "nothing is left to go on with");
        // Another one does not count it again, and one that is given up counts.
        s.restart(4);
        assert_eq!(s.records(Game::Blocks).next().unwrap().played, 1);
        play(&mut s);
        s.restart(5);
        assert_eq!(s.records(Game::Blocks).next().unwrap().played, 2);
        store(&mut s, &mut disk);
        assert_eq!(again(&disk).records(Game::Blocks).next(), s.records(Game::Blocks).next());
        s.clear(Game::Blocks);
        assert_eq!(s.records(Game::Blocks).count(), 0);
        assert_eq!(s.next_news(), Some(SCORES));
    }

    /// Solitaire without a move left can still be taken back, so it waits.
    #[test]
    fn a_stuck_deal_is_not_over() {
        let mut s = shelf();
        s.open(Game::Solitaire, 1);
        // Two black aces under everything else is one of many such boards.
        let stuck = (0..3000)
            .map(|seed| {
                let cfg = solitaire::Config { passes: 1, winnable: false, ..solitaire::Config::DEFAULT };
                let mut g = solitaire::Solitaire::new(cfg, seed);
                while g.draw() {}
                g
            })
            .find(solitaire::Solitaire::stuck)
            .unwrap();
        s.put(Session::Solitaire(stuck));
        assert!(!s.settle());
        s.keep();
        assert!(s.progress(Game::Solitaire).is_some());
        assert_eq!(s.next_news(), Some(Game::Solitaire as u8));
    }

    #[test]
    fn rules_count_from_the_next_game() {
        let mut disk = core::array::from_fn(|_| Vec::new());
        let mut s = shelf();
        s.open(Game::Tiles, 1);
        s.set_rule(Game::Tiles, 0, 2);
        s.set_rule(Game::Tiles, 0, 3);
        s.set_rule(Game::Tiles, 9, 0);
        play(&mut s);
        s.keep();
        store(&mut s, &mut disk);
        let mut s = again(&disk);
        assert_eq!(s.rules(Game::Tiles), [2, 1, 1, 0, 0]);
        s.open(Game::Tiles, 2);
        let side = |s: &Shelf| match &s.session {
            Session::Tiles(g) => g.n(),
            _ => 0,
        };
        assert_eq!(side(&s), 4);
        s.restart(3);
        assert_eq!(side(&s), 6);
        // The one before was counted under its own rules.
        let r = *s.records(Game::Tiles).next().unwrap();
        assert_eq!(Game::Tiles.rules_of(r.variant), [Some(0), Some(1), Some(1), None, None]);
    }

    #[test]
    fn rules_and_their_numbers() {
        for g in Game::ALL {
            let n = g.choices();
            for i in 0..n.iter().map(|n| usize::from((*n).max(1))).product() {
                let mut left = i;
                let r: Rules = n.map(|n| {
                    let c = left % usize::from(n.max(1));
                    left /= usize::from(n.max(1));
                    c as u8
                });
                assert_eq!(g.sanitised(r), r);
                let v = g.variant(&r);
                assert_ne!(v, scores::BANK);
                for (row, c) in g.rules_of(v).into_iter().enumerate() {
                    let counts = n[row] > 0 && !g.aside().contains(&row);
                    assert_eq!(c, counts.then_some(r[row]));
                }
            }
        }
    }

    #[test]
    fn a_long_game_is_put_away_at_times() {
        let mut s = shelf();
        s.open(Game::Tiles, 1);
        let mut writes = 0;
        for ms in (1000..3_600_000).step_by(1000) {
            play(&mut s);
            if s.session.over() || !matches!(&s.session, Session::Tiles(g) if g.can_move()) {
                s.put(Session::Tiles(tiles::Tiles::new(tiles::Config::DEFAULT, ms)));
            }
            s.keep_at_times(ms);
            while let Some(p) = s.next_news() {
                writes += 1;
                s.stored(p);
            }
        }
        assert!((10..=12).contains(&writes), "{writes}");
    }

    /// All parts at their largest fit into one sector of the store, which is
    /// where it has to find room for them.
    #[test]
    fn everything_fits_into_one_sector() {
        let mut s = shelf();
        let mut all = 0;
        for g in Game::ALL {
            let mut most = 0;
            for row in 0..ROWS {
                for c in 0..g.choices()[row] {
                    s.rules[g as usize] = g.first();
                    s.rules[g as usize][row] = c;
                    s.session = Session::None;
                    s.start(g, 5);
                    for _ in 0..150 {
                        if s.session.over() || matches!(&s.session, Session::Bricks(b) if b.score() > 0) {
                            break;
                        }
                        match &mut s.session {
                            Session::Solitaire(b) => _ = b.draw(),
                            Session::Tiles(b) => _ = tiles::Dir::ALL.into_iter().any(|d| b.slide(d).is_some()),
                            Session::Salvo(_) => break,
                            _ => play(&mut s),
                        }
                    }
                    let n = s.session.encode(&mut s.scratch[ROWS..]).expect("fits its slot") + ROWS;
                    most = most.max(n);
                }
            }
            std::eprintln!("{g:?}: {most} bytes");
            all += most;
        }
        all += scores::MAX_BYTES + GAMES * ROWS;
        std::eprintln!("all: {all} bytes, Shelf {} in memory", size_of::<Shelf>());
        // A header of 12 bytes each, rounded up to four, and the sector's own.
        assert!(all + usize::from(PARTS) * 16 + 16 < 4096 * 6 / 10, "room for some news in each sector");
        assert!(size_of::<Shelf>() < 5 * 1024);
    }

    #[test]
    fn damaged_bytes_are_no_game() {
        let mut s = shelf();
        s.open(Game::Tiles, 1);
        play(&mut s);
        s.keep();
        let good = s.out(0).to_vec();
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0x15;
            for cut in [&bad[..], &good[..i]] {
                let mut t = shelf();
                t.load(0, cut);
                t.open(Game::Tiles, 9);
                assert_eq!(t.game(), Some(Game::Tiles));
            }
        }
        let mut t = shelf();
        for p in 0..=u8::MAX {
            t.load(p, &[0xFF; 700]);
            t.load(p, &[]);
        }
        assert_eq!(t.rules, shelf().rules);
    }
}
