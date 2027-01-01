//! A game on the screen: what all five have in common.
//!
//! **Time.** Blocks, Bricks and Salvo run by [`StepClock`]. The screen asks to
//! be woken for the next picture ([`Ui::wake_at`]), and [`Screen::beat`] then
//! runs the steps that have passed; drawing only shows where things are.
//! Whatever lies over the screen, or takes its place, stops Blocks and Bricks,
//! and they wait until somebody goes on. The other three wait by nature.
//!
//! **E-paper.** The model of the panel in `uc8253` (example `legibility`),
//! asked for a ball that moves: with short refreshes, 30 a second, one of 12
//! px at 90 px/s is 11 % as dark as print, and gone in its own trail. With
//! long ones of eight pulses, eleven a second, it is about 50 %. So
//! [`Screen::moves`] asks the panel for those, and [`PICTURE_MS`] is the time
//! that one takes. More pictures would only be skipped.

use super::pad::{self, Pad};
use super::{blocks, bricks, grouped, name, points, salvo, seed, solitaire, tiles, time};
use crate::screen::{Cx, Message, Nav, Question, Screen};
use crate::screens::Id;
use crate::strings::Strings;
use hand_games::shelf::Game;
use hand_games::{Advance, Input, Session, Shelf, StepClock, ms_to_steps};
use hand_ui::font::{Font, UI, UI_BOLD};
use hand_ui::tokens::layout;
use hand_ui::{BAR_TOP, Button, CONTENT, Ink, Menu, Rect, Str, Switch, Ui, text};

/// Between two pictures of a game that moves.
pub const PICTURE_MS: u64 = 90;
/// Between two cards that go up by themselves.
const CARD_MS: u64 = 180;
/// Thinking longer than this about a move counts no further, ms.
const THINKING: u64 = 60_000;
/// For so long after its end a game takes no answer, ms: the key that ended it
/// or was meant for it would begin the next one, and nobody saw the result.
const RESULT_MS: u64 = 600;

/// Where the fields of all games lie: between the title and the command bar.
pub const FIELD: Rect = CONTENT;

/// What a game's screen asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ask {
    New,
    Scores,
    /// Stop, or go on.
    Pause,
}

/// What a finger or a key is about, between two events.
#[derive(Clone, Copy, Default)]
pub struct Hand {
    /// Blocks: columns that this touch has moved the piece by.
    pub slid: i32,
    /// Blocks: a finger drags the piece down. Bricks: one leads the paddle.
    pub down: bool,
    /// Solitaire: the pile and the cards that a finger drags, and the pile
    /// under it.
    pub from: Option<(u8, u8)>,
    pub to: Option<u8>,
}

/// What a game's page gets.
pub struct Table<'a> {
    pub s: &'static Strings,
    pub shelf: &'a mut Shelf,
    pub hand: &'a mut Hand,
    /// Stopped, or not begun yet.
    pub paused: bool,
}

impl Table<'_> {
    /// Keys and touches are for the game, not for the bar and the box.
    pub fn is_live(&self) -> bool {
        !self.paused && self.shelf.finish().is_none()
    }

    /// The best result so far, as a number.
    pub fn best(&self) -> u32 {
        self.shelf.best().map_or(0, |r| r.best)
    }

    /// How the game ended, for the box over it: the result, and what it is
    /// worth.
    pub fn verdict(&self) -> [Str<48>; 2] {
        let Some(f) = self.shelf.finish() else { return [Str::new(), Str::new()] };
        let s = self.s;
        let show = |n: u32| -> Str<48> {
            if f.outcome.lower_is_better { time(n).as_str().into() } else { points(s, n).as_str().into() }
        };
        // A time counts only if the goal was reached.
        let first = if f.outcome.ranked { show(f.outcome.result) } else { Str::new() };
        let second = match self.shelf.best() {
            _ if f.new_best => s.game_new_best.into(),
            Some(r) if f.outcome.lower_is_better => text!("{} {}", s.game_best, time(r.best)),
            Some(r) => text!("{} {}", s.game_best, grouped(r.best)),
            None => Str::new(),
        };
        [first, second]
    }
}

#[derive(Default)]
pub struct Play {
    game: usize,
    /// The clock runs.
    running: bool,
    clock: StepClock,
    pad: Pad,
    hand: Hand,
    /// Salvo shows a flight at half its speed: a step is left over.
    half: bool,
    /// Solitaire's time was counted up to here.
    seen: u64,
    /// The last picture had something in it that goes on by itself.
    moving: bool,
    /// When it ended.
    ended: u64,
}

const NEW: u32 = 1;

// Menu items; their letters keep clear of `shell::TEXT_LETTERS`.
const MENU_NEW: u16 = 0;
const MENU_RULES: u16 = 1;
const MENU_SCORES: u16 = 2;
const MENU_HELP: u16 = 3;

impl Play {
    fn is(&self) -> Game {
        Game::at(self.game)
    }

    /// It has a clock that must be stopped when nobody looks.
    fn races(&self) -> bool {
        matches!(self.is(), Game::Blocks | Game::Bricks)
    }

    /// Lets go of every key, and stops what does not wait by itself.
    fn stop(&mut self, shelf: &mut Shelf) {
        match &mut shelf.session {
            Session::Blocks(g) => g.release_all(),
            Session::Bricks(g) => g.release_all(),
            Session::Salvo(g) => g.release_all(),
            Session::Solitaire(_) | Session::Tiles(_) | Session::None => {}
        }
        self.running &= !self.races();
        self.clock.reset();
        (self.pad, self.hand) = (Pad::default(), Hand::default());
    }

    /// Whether a picture follows by itself.
    fn next(&self, shelf: &Shelf) -> Option<u64> {
        if shelf.finish().is_some() {
            return None;
        }
        match &shelf.session {
            Session::Blocks(_) => self.running.then_some(PICTURE_MS),
            Session::Bricks(g) => {
                let hand = self.hand.down || self.pad.is_held();
                (self.running && (bricks::moves(g) || hand)).then_some(PICTURE_MS)
            }
            Session::Salvo(g) => (salvo::moves(g) || self.pad.is_held()).then_some(PICTURE_MS),
            Session::Solitaire(g) => g.completing().then_some(CARD_MS),
            Session::Tiles(_) | Session::None => None,
        }
    }

    fn begin(&mut self, cx: &mut Cx<'_>) {
        let seed = seed(cx);
        cx.sys.games_mut().restart(seed);
        self.stop(cx.sys.games_mut());
        // Whoever asks for a new game is there and ready.
        (self.running, self.seen) = (true, cx.now);
    }

    fn ask_new(&mut self, cx: &mut Cx<'_>) {
        let shelf = cx.sys.games_mut();
        if shelf.finish().is_some() || !shelf.session.begun() {
            return self.begin(cx);
        }
        self.stop(shelf);
        let s = cx.s;
        cx.ask(Question { id: NEW, head: s.game_new, body: s.game_new_why.into(), icon: None, yes: s.game_new });
    }

    fn settle(&mut self, shelf: &mut Shelf, now: u64) {
        if shelf.settle() {
            self.ended = now;
        }
    }

    /// Counts the time that somebody thinks about a deal.
    fn think(&mut self, shelf: &mut Shelf, now: u64) {
        let gone = now.saturating_sub(self.seen).min(THINKING);
        let steps = ms_to_steps(gone as u32);
        if let Session::Solitaire(g) = &mut shelf.session
            && steps > 0
        {
            g.pass(steps);
            self.seen = now;
        }
    }
}

impl Screen for Play {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        let game = Game::at(arg as usize);
        let seed = seed(cx);
        let shelf = cx.sys.games_mut();
        shelf.open(game, seed);
        // A ball waits on the paddle; a piece would fall at once.
        let fresh = game == Game::Bricks && !shelf.session.begun();
        shelf.settle();
        (self.game, self.seen) = (game as usize, cx.now);
        self.running = !self.races() || fresh;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, now) = (cx.s, cx.now);
        ui.title_back(name(s, self.is()));
        let shelf = cx.sys.games_mut();
        let mut t = Table { s, shelf, hand: &mut self.hand, paused: !self.running };
        let ask = match self.game {
            0 => tiles::view(ui, &mut t),
            1 => solitaire::view(ui, &mut t),
            2 => blocks::view(ui, &mut t),
            3 => bricks::view(ui, &mut t),
            _ => salvo::view(ui, &mut t),
        };
        if ui.drawing() {
            let next = self.next(shelf).filter(|_| !ui.is_covered());
            self.moving = next == Some(PICTURE_MS);
            if let Some(ms) = next {
                ui.wake_at(ui.now + ms);
            }
            return Nav::Stay;
        }
        self.think(shelf, now);
        self.settle(shelf, now);
        shelf.keep_at_times(now);
        let too_soon = shelf.finish().is_some() && now < self.ended + RESULT_MS;
        match ask.filter(|_| !too_soon) {
            Some(Ask::New) => self.ask_new(cx),
            Some(Ask::Scores) => return Nav::Go(Id::GameScores, self.game as u32),
            Some(Ask::Pause) if self.running => self.stop(cx.sys.games_mut()),
            Some(Ask::Pause) => self.running = true,
            None => {}
        }
        Nav::Stay
    }

    fn switch(&mut self, cx: &mut Cx<'_>, k: Switch, down: bool) {
        if !self.running || cx.sys.games().finish().is_some() {
            return;
        }
        let shelf = cx.sys.games_mut();
        // Space has two hands' worth of room: it drops the piece.
        if k == Switch::Space && down {
            match &mut shelf.session {
                Session::Blocks(g) => _ = g.drop_now(),
                Session::Bricks(g) => _ = g.input(Input::Press(hand_games::Button::Ok)),
                _ => {}
            }
        }
        let Some(i) = self.pad.switch(k, down, cx.now) else { return };
        match &mut shelf.session {
            Session::Blocks(g) => _ = g.input(i),
            Session::Bricks(g) => _ = g.input(i),
            Session::Salvo(g) => _ = g.input(i),
            // These hear the key in `view`.
            Session::Solitaire(_) | Session::Tiles(_) | Session::None => {}
        }
        self.settle(shelf, cx.now);
    }

    fn beat(&mut self, cx: &mut Cx<'_>, covered: bool) {
        let shelf = cx.sys.games_mut();
        if covered {
            return self.stop(shelf);
        }
        let n = match self.clock.advance(cx.now) {
            Advance::Steps(n) if self.running => n,
            // Something held the interface up: nobody saw that time.
            _ => return,
        };
        // Of a held key only the four directions repeat.
        _ = self.pad.poll(cx.now);
        for _ in 0..n {
            match &mut shelf.session {
                Session::Blocks(g) => _ = g.step(),
                Session::Bricks(g) => _ = g.step(),
                Session::Salvo(g) => {
                    self.half = !self.half && salvo::flies(g);
                    if !self.half {
                        g.step();
                    }
                }
                Session::Solitaire(_) | Session::Tiles(_) | Session::None => break,
            }
        }
        if let Session::Solitaire(g) = &mut shelf.session
            && g.completing()
        {
            for _ in 0..hand_games::solitaire::AUTO_STEPS {
                g.step();
            }
        }
        self.settle(shelf, cx.now);
        shelf.keep_at_times(cx.now);
    }

    fn moves(&self) -> bool {
        self.moving
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        m.item(s.game_new, 'N', MENU_NEW);
        m.group();
        m.item(s.game_settings, 'S', MENU_RULES);
        m.item(s.game_scores, 'R', MENU_SCORES);
        m.item(s.game_help, 'H', MENU_HELP);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let game = self.game as u32;
        match m {
            Message::Command(MENU_NEW) => self.ask_new(cx),
            Message::Command(MENU_RULES) => return Nav::Go(Id::GameRules, game),
            Message::Command(MENU_SCORES) => return Nav::Go(Id::GameScores, game),
            Message::Command(MENU_HELP) => return Nav::Go(Id::GameHelp, game),
            Message::Confirmed(NEW) => self.begin(cx),
            _ => {}
        }
        Nav::Stay
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        name(cx.s, self.is()).into()
    }

    /// Also when an alarm rings or the device is locked.
    fn leave(&mut self, cx: &mut Cx<'_>) {
        let shelf = cx.sys.games_mut();
        self.think(shelf, cx.now);
        self.stop(shelf);
        shelf.keep();
    }
}

// -- what the games share -----------------------------------------------------

/// Drops a key press that the game already got through [`Screen::switch`].
pub fn drop_keys(ui: &mut Ui<'_>) {
    if !ui.shortcut(' ') {
        pad::pressed(ui);
    }
}

/// A box over the game with a headline and up to two lines.
pub fn notice(ui: &mut Ui<'_>, middle: i32, head: &str, lines: [&str; 2]) {
    if !ui.drawing() {
        return;
    }
    let n = lines.iter().filter(|l| !l.is_empty()).count() as i32;
    let (bold, plain) = (ui.c.face(&UI_BOLD), ui.c.face(&UI));
    let wide =
        |bold: &Font, plain: &Font| lines.iter().map(|l| plain.width(l)).max().unwrap_or(0).max(bold.width(head)) + 28;
    // The large letters, if the widest line has room in them.
    let (w, lead) = match wide(bold, plain) {
        w if w <= 224 => (w, 7 + plain.cap),
        _ => (wide(&UI_BOLD, &UI), 16),
    };
    let h = 10 + lead * (n + 1);
    let r = Rect::new((CONTENT.w - w) / 2, middle - h / 2, w, h);
    ui.c.round(r.inset(-2), layout::RADIUS + 1, Ink::White);
    ui.c.card(r, layout::RADIUS, layout::RULE, Ink::Black, Ink::White);
    ui.c.label_centre(CONTENT.w / 2, r.y + 9, w - 28, head, &UI_BOLD, Ink::Black);
    for (i, l) in lines.iter().filter(|l| !l.is_empty()).enumerate() {
        ui.c.label_centre(CONTENT.w / 2, r.y + 9 + lead * (i as i32 + 1), w - 28, l, &UI, Ink::Black);
    }
}

/// The command bar of a game that is over or stands still.
pub fn idle_bar(ui: &mut Ui<'_>, t: &Table<'_>) -> Option<Ask> {
    let s = t.s;
    let over = t.shelf.finish().is_some();
    let mut ask = None;
    let mut bar = ui.bar();
    if !over && bar.left(Button::new(s.game_go_on).enter()) {
        ask = Some(Ask::Pause);
    }
    if bar.left(if over { Button::new(s.new).enter() } else { s.new.into() }) {
        ask = Some(Ask::New);
    }
    if bar.right(s.game_scores) {
        ask = Some(Ask::Scores);
    }
    if ui.shortcut('n') {
        ask = Some(Ask::New);
    } else if !over && ui.shortcut('p') {
        ask = Some(Ask::Pause);
    }
    ask
}

/// A tap anywhere on a game that stands still lets it go on.
pub fn tap_to_go_on(ui: &mut Ui<'_>, t: &Table<'_>) -> Option<Ask> {
    (ui.touched(FIELD).clicked && t.shelf.finish().is_none()).then_some(Ask::Pause)
}

/// Why the game stands still.
pub fn say_paused(ui: &mut Ui<'_>, t: &Table<'_>, middle: i32) {
    let s = t.s;
    if t.shelf.session.begun() {
        notice(ui, middle, s.game_paused, [s.game_paused_why, ""]);
    } else {
        notice(ui, middle, s.game_ready, [s.game_ready_why, ""]);
    }
}

/// A small number at the right of the command bar.
pub fn bar_number(ui: &mut Ui<'_>, n: &str) {
    ui.c.label_right(232, BAR_TOP + 13, 224, n, &UI_BOLD, Ink::Black);
}
