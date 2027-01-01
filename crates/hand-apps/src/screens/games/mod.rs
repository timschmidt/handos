//! `74-game` to `74k-weapons`: the list of games, and their rules, scores
//! and help. [`Play`] is the game itself.
//!
//! The rules and what is saved are `hand-games`' affair; here is only what is
//! seen and touched.

mod blocks;
mod bricks;
mod pad;
mod play;
mod salvo;
mod solitaire;
mod tiles;

pub use play::Play;

use super::Id;
use super::parts::{choose, restore_list, save_list};
use crate::screen::{Cx, Message, Nav, Question, Resume, Screen};
use crate::strings::{Strings, starts_with};
use hand_games::shelf::{Game, Progress};
use hand_games::{Record, Shelf};
use hand_ui::font::{NUM26, SMALL, UI, UI_BOLD};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    BAR_TOP, CONTENT, Canvas, Ink, Key, ListEvent, ListState, Rect, Row, Str, Ui, draw_keycap, draw_row, icons, text,
};

/// 12,804, as people write it.
pub(super) fn grouped(n: u32) -> Str<16> {
    match (n / 1_000_000, n / 1000 % 1000, n % 1000) {
        (0, 0, c) => text!("{c}"),
        (0, b, c) => text!("{b},{c:03}"),
        (a, b, c) => text!("{},{b:03},{c:03}", if a < 1000 { text!("{a}") as Str<8> } else { text!("{}", a) }),
    }
}

/// 6:42
pub(super) fn time(ms: u32) -> Str<16> {
    text!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
}

pub(super) fn points(s: &Strings, n: u32) -> Str<24> {
    if n == 1 { s.game_points[0].into() } else { text!("{} {}", grouped(n), s.game_points[1]) }
}

/// Whether results under these rules are times.
fn timed(game: Game, rules: &[Option<u8>]) -> bool {
    matches!((game, rules), (Game::Solitaire, [_, _, Some(1), ..]) | (Game::Blocks, [Some(1), ..]))
}

/// A result under the rules that `variant` stands for.
pub(super) fn result(game: Game, variant: u16, n: u32) -> Str<16> {
    if timed(game, &game.rules_of(variant)) { time(n) } else { grouped(n) }
}

fn name(s: &Strings, game: Game) -> &'static str {
    s.games[game as usize]
}

/// The choice of a game in the command bar.
fn choose_game(cx: &mut Cx<'_>, on: usize) {
    let s = cx.s;
    choose(cx, 0, s.games, Some(on));
}

/// A number for a new game that nobody can foresee.
pub(super) fn seed(cx: &Cx<'_>) -> u64 {
    let m = cx.sys.now().moment();
    let clock = i64::from(m.day) * 1440 + i64::from(m.minute);
    hand_games::Rng::seed_from(clock.unsigned_abs(), cx.now)
}

// -- the list ---------------------------------------------------------------

const TALL: i32 = 52;

#[derive(Default)]
pub struct Games {
    list: ListState,
}

/// A small picture of each game, 32 by 32.
fn picture(c: &mut Canvas<'_>, x: i32, y: i32, game: Game, ink: Ink) {
    let paper = ink.flip();
    let mut fill = |x0, y0, w, h| c.fill(Rect::new(x + x0, y + y0, w, h), ink);
    match game {
        Game::Tiles => {
            for (i, j) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let r = Rect::new(x + 1 + i * 16, y + 1 + j * 16, 14, 14);
                c.card(r, 3, 2, ink, if i == j { paper } else { ink });
            }
        }
        Game::Solitaire => {
            c.round_frame(Rect::new(x + 2, y + 2, 20, 26), 3, 2, ink);
            c.card(Rect::new(x + 9, y + 5, 21, 26), 3, 2, ink, paper);
            solitaire::suit(c, x + 15, y + 13, 0, 1, ink);
        }
        Game::Blocks => {
            for (i, j) in [(1, 0), (0, 1), (1, 1), (2, 1)] {
                fill(7 + i * 6, 2 + j * 6, 5, 5);
            }
            for (i, j) in [(0, 0), (4, 0), (0, 1), (1, 1), (2, 1), (4, 1)] {
                fill(1 + i * 6, 20 + j * 6, 5, 5);
            }
        }
        Game::Bricks => {
            for (i, j) in [(0, 0), (1, 0), (2, 0), (0, 1), (2, 1)] {
                fill(1 + i * 10, 2 + j * 6, 9, 5);
            }
            fill(8, 27, 16, 3);
            c.disc(Rect::new(x + 13, y + 17, 6, 6), ink);
        }
        Game::Salvo => {
            fill(3, 21, 12, 4);
            fill(1, 25, 16, 4);
            fill(0, 30, 32, 2);
            for (i, j) in [(21, 9), (25, 8), (29, 10)] {
                fill(i, j, 2, 2);
            }
            c.line((x + 9, y + 21), (x + 18, y + 13), 3, ink);
        }
    }
}

/// "Saved: 3,268 points"
fn saved(s: &Strings, p: Option<Progress>) -> Str<48> {
    match p {
        None => s.game_none.into(),
        Some(Progress::Points(n)) => text!("{} {}", s.game_saved, points(s, n)),
        Some(Progress::Cards(n)) => text!("{} {n} {}", s.game_saved, s.game_cards),
        Some(Progress::Round(n)) => text!("{} {} {n}", s.game_saved, s.game_round),
    }
}

/// "Best: 12,804", under the rules for the next game.
fn best(s: &Strings, shelf: &Shelf, game: Game) -> Str<48> {
    let now = game.variant(&shelf.rules(game));
    match shelf.records(game).next().filter(|r| r.variant == now && r.best > 0) {
        Some(r) => text!("{} {}", s.game_best, result(game, now, r.best)),
        None => s.game_no_best.into(),
    }
}

impl Screen for Games {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(name_of_app(s));
        let shelf = cx.sys.games();
        let event = ui.autofocus().list(CONTENT, TALL, Game::ALL.len(), &mut self.list, |c, r, i, on| {
            let (game, ink) = (Game::at(i), if on { Ink::White } else { Ink::Black });
            c.fill(r, ink.flip());
            picture(c, 10, r.y + 10, game, ink);
            c.label(54, r.y + 9, 180, name(s, game), &UI_BOLD, ink);
            c.label(54, r.y + 24, 180, &saved(s, shelf.progress(game)), &SMALL, ink);
            c.label(54, r.y + 37, 180, &best(s, shelf, game), &SMALL, ink);
            if !on {
                c.dots(8, r.bottom() - 1, 224, Ink::Black);
            }
        });
        let game = self.list.sel() as u32;
        let mut bar = ui.bar();
        if bar.left(s.game_settings) {
            return Nav::Go(Id::GameRules, game);
        }
        if bar.left(s.game_help) {
            return Nav::Go(Id::GameHelp, game);
        }
        if bar.right(s.game_scores) {
            return Nav::Go(Id::GameScores, game);
        }
        match event {
            Some(ListEvent::Open(i)) => Nav::Go(Id::Game, i as u32),
            // A finger has no focus to say whose settings are meant.
            Some(ListEvent::Hold(_)) => {
                choose(cx, 0, [s.open, s.game_settings, s.game_help, s.game_scores], None);
                Nav::Stay
            }
            None => {
                self.look_up(ui, s);
                Nav::Stay
            }
        }
    }

    fn message(&mut self, _: &mut Cx<'_>, m: Message) -> Nav {
        const PAGES: [Id; 4] = [Id::Game, Id::GameRules, Id::GameHelp, Id::GameScores];
        match m {
            Message::Chosen(i) => {
                PAGES.get(usize::from(i)).map_or(Nav::Stay, |id| Nav::Go(*id, self.list.sel() as u32))
            }
            _ => Nav::Stay,
        }
    }

    fn save(&self) -> Resume {
        save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = restore_list(r);
    }
}

fn name_of_app(s: &Strings) -> &'static str {
    s.apps[18]
}

impl Games {
    /// The next game that begins with a typed letter.
    fn look_up(&mut self, ui: &mut Ui<'_>, s: &Strings) {
        let Some(c) = ui.typed() else { return };
        let n = s.games.len();
        let is = |i: &usize| starts_with(s.games[*i], c.encode_utf8(&mut [0; 4]));
        if let Some(i) = (1..=n).map(|d| (self.list.sel() + d) % n).find(is) {
            self.list.select(i);
        }
    }
}

// -- rules for the next game --------------------------------------------------

#[derive(Default)]
pub struct GameRules {
    game: usize,
    list: ListState,
}

/// Answers of a row begin here, those of the game's choice at 0.
const ROW_BASE: u16 = 100;

impl Screen for GameRules {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.game = Game::at(arg as usize) as usize;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, game) = (cx.s, Game::at(self.game));
        ui.title_back(name(s, game));
        let (rows, rules) = (s.rules(self.game), cx.sys.games().rules(game));
        let value = |i: usize| rows[i].options().get(usize::from(rules[i])).copied().unwrap_or("");
        let area = Rect::new(0, CONTENT.y, CONTENT.w, rows.len() as i32 * ROW);
        let event = ui.autofocus().list(area, ROW, rows.len(), &mut self.list, |c, r, i, on| {
            draw_row(c, r, &Row::new(rows[i].name).second(rows[i].note).value(value(i)), on);
        });
        ui.c.label(8, BAR_TOP - 16, 224, s.game_from_next, &SMALL, Ink::Black);
        if let Some(ListEvent::Open(i) | ListEvent::Hold(i)) = event {
            choose(cx, ROW_BASE, rows[i].options(), Some(rules[i].into()));
        }
        let mut bar = ui.bar();
        if bar.left(s.game_help) {
            return Nav::Replace(Id::GameHelp, self.game as u32);
        }
        if bar.left(s.game_scores) {
            return Nav::Replace(Id::GameScores, self.game as u32);
        }
        if bar.pop(name(s, game)) {
            choose_game(cx, self.game);
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Chosen(i) if i >= ROW_BASE => {
                cx.sys.games_mut().set_rule(Game::at(self.game), self.list.sel(), (i - ROW_BASE) as u8);
            }
            Message::Chosen(i) => (self.game, self.list) = (Game::at(i.into()) as usize, ListState::new()),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, self.game as u32, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.list, self.game) = (restore_list(r), Game::at(r.0[2] as usize) as usize);
    }
}

// -- scores -------------------------------------------------------------------

#[derive(Default)]
pub struct GameScores {
    game: usize,
    list: ListState,
}

/// "One, no limit, points, checked": the rules that count for a result.
fn label(s: &'static Strings, game: Game, variant: u16) -> Str<96> {
    let mut out: Str<96> = Str::new();
    for (row, c) in s.rules(game as usize).iter().zip(game.rules_of(variant)) {
        let Some(word) = c.and_then(|c| row.options().get(usize::from(c))) else { continue };
        if out.is_empty() {
            out.push_str(word);
            continue;
        }
        out.push_str(", ");
        let mut letters = word.chars();
        let first = letters.next().into_iter();
        if s.nouns_are == "large" {
            first.for_each(|f| out.push(f));
        } else {
            first.flat_map(char::to_lowercase).for_each(|f| out.push(f));
        }
        out.push_str(letters.as_str());
    }
    out
}

impl Screen for GameScores {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.game = Game::at(arg as usize) as usize;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        const HEAD: i32 = CONTENT.y + 72;
        let (s, game) = (cx.s, Game::at(self.game));
        ui.title_back(s.game_scores);
        let shelf = cx.sys.games();
        let count = shelf.records(game).count();
        if count == 0 {
            ui.empty(&icons::APP_GAMES, s.game_no_results, s.game_no_results_why, None);
        } else {
            let (played, won) =
                shelf.records(game).fold((0, 0), |(p, w), r| (r.played.saturating_add(p), w + u32::from(r.won)));
            let share = u64::from(won) * 100 / u64::from(played.max(1));
            // Bricks cannot be won.
            let all: [(Str<16>, &str); 3] =
                [(grouped(played), s.game_played), (grouped(won), s.game_won), (text!("{share} %"), s.game_share)];
            let shown = if game == Game::Bricks { 1 } else { 3 };
            for (i, (n, word)) in all.iter().enumerate().take(shown) {
                let x = 40 + 80 * i as i32;
                ui.c.text_centre(x, CONTENT.y + 12, n, &NUM26, Ink::Black);
                ui.c.label_centre(x, CONTENT.y + 38, 60, word, &SMALL, Ink::Black);
            }
            ui.section(CONTENT.y + 52, s.game_results);
            let area = Rect::new(0, HEAD, CONTENT.w, (BAR_TOP - HEAD) / ROW * ROW);
            ui.autofocus().list(area, ROW, count, &mut self.list, |c, r, i, on| {
                let Some(rec) = shelf.records(game).nth(i) else { return };
                let best: Str<16> = if rec.best > 0 { result(game, rec.variant, rec.best) } else { "–".into() };
                let row = Row::new(&best).bold();
                draw_row(c, r, &row.second(&label(s, game, rec.variant)).corner(&tally(s, game, rec)), on);
            });
        }
        let mut bar = ui.bar();
        if count > 0 && bar.left(s.game_clear) {
            cx.ask(Question {
                id: 0,
                head: s.game_clear_ask,
                body: s.game_clear_why.into(),
                icon: Some(&icons::TRASH),
                yes: s.game_clear_yes,
            });
        }
        if bar.pop(name(s, game)) {
            choose_game(cx, self.game);
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Chosen(i) => (self.game, self.list) = (Game::at(i.into()) as usize, ListState::new()),
            Message::Confirmed(_) => cx.sys.games_mut().clear(Game::at(self.game)),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, self.game as u32, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.list, self.game) = (restore_list(r), Game::at(r.0[2] as usize) as usize);
    }
}

/// "41 played, 18 won"
fn tally(s: &Strings, game: Game, r: &Record) -> Str<40> {
    if game == Game::Bricks || (r.won == 0 && game == Game::Blocks) {
        return text!("{} {}", r.played, s.game_played_small);
    }
    text!("{} {}, {} {}", r.played, s.game_played_small, r.won, s.game_won_small)
}

// -- help -----------------------------------------------------------------------

#[derive(Default)]
pub struct GameHelp {
    game: usize,
}

impl Screen for GameHelp {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.game = Game::at(arg as usize) as usize;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, guide) = (cx.s, &cx.s.game_guides[self.game]);
        ui.title_back(s.game_help);
        let keys = || guide.keys.iter().filter_map(|k| k.split_once(": "));
        let y = ui.c.prose(
            (8, CONTENT.y + 8),
            224,
            16,
            guide.rules,
            &UI,
            Ink::Black,
            BAR_TOP - 54 - 18 * keys().count() as i32 - 16 * UI.lines(guide.touch, 224).count() as i32,
        );
        let mut y = ui.section(y + 1, s.game_keys);
        for (caps, what) in keys() {
            let mut x = 8;
            for k in caps.split(' ') {
                draw_keycap(&mut ui.c, x, y + 1, k, Ink::Black);
                x += hand_ui::font::SMALL_BOLD.width(k).max(8) + 10;
            }
            ui.c.label(x.max(66), y + 4, 232 - x.max(66), what, &UI, Ink::Black);
            y += 18;
        }
        let y = ui.section(y + 2, s.game_touch);
        ui.c.prose((8, y + 3), 224, 16, guide.touch, &UI, Ink::Black, BAR_TOP - 3);
        let mut bar = ui.bar();
        if bar.left(s.game_settings) {
            return Nav::Replace(Id::GameRules, self.game as u32);
        }
        if bar.left(s.game_scores) {
            return Nav::Replace(Id::GameScores, self.game as u32);
        }
        if bar.pop(s.games[self.game]) {
            choose_game(cx, self.game);
        }
        // The pages turn with the keys that turn pages elsewhere.
        let n = Game::ALL.len();
        if ui.key(Key::Right) || ui.key(Key::PageDown) {
            self.game = (self.game + 1) % n;
        } else if ui.key(Key::Left) || ui.key(Key::PageUp) {
            self.game = (self.game + n - 1) % n;
        }
        Nav::Stay
    }

    fn message(&mut self, _: &mut Cx<'_>, m: Message) -> Nav {
        if let Message::Chosen(i) = m {
            self.game = Game::at(i.into()) as usize;
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        Resume([self.game as u32, 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.game = Game::at(r.0[0] as usize) as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::EN;
    use hand_games::shelf::Rules;

    #[test]
    fn numbers_are_grouped() {
        for (n, want) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (12_804, "12,804"),
            (1_000_007, "1,000,007"),
            (u32::MAX, "4294,967,295"),
        ] {
            assert_eq!(grouped(n), want);
        }
        assert_eq!((time(402_000).as_str(), time(59_999).as_str()), ("6:42", "0:59"));
    }

    /// The words fit the rules, and every page of help its screen.
    #[test]
    fn words_for_every_rule() {
        for g in Game::ALL {
            let (rows, n) = (EN.rules(g as usize), g.choices());
            for (i, n) in n.into_iter().enumerate() {
                assert_eq!(rows.get(i).map_or(0, |r| r.options().len()), usize::from(n), "{g:?} {i}");
            }
            assert!(
                rows.iter()
                    .all(|r| UI.width(r.name) + 24 < 224 - r.options().iter().map(|o| UI.width(o)).max().unwrap())
            );
            let guide = &EN.game_guides[g as usize];
            let lines = |t: &str| UI.lines(t, 224).count() as i32;
            let h = 8
                + 16 * lines(guide.rules)
                + 21
                + 18 * guide.keys.iter().filter(|k| !k.is_empty()).count() as i32
                + 22
                + 3
                + 16 * lines(guide.touch);
            assert!(h <= CONTENT.h, "{g:?}: {h}");
        }
        assert_eq!(
            label(&EN, Game::Solitaire, Game::Solitaire.variant(&Rules::default())),
            "One, no limit, points, checked"
        );
    }
}
