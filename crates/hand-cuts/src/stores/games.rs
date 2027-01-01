//! The games that were left, their scores and rules.
use crate::chip::Chip;
use crate::{Dice, Medium, Store, Sum, Truth};
use hand_games::shelf::{Game, PARTS, ROWS};
use hand_games::{Session, Shelf, tiles};
use hand_system::games::Saves;

/// The bytes of each part.
type Parts = Vec<Sum>;
/// The part with the scores.
const SCORES: usize = 5;

pub struct Games {
    shelf: Box<Shelf>,
}

impl Games {
    fn mount(&mut self, chip: &Chip) -> Option<Saves<'_, crate::chip::Area>> {
        *self.shelf = Shelf::new();
        Saves::mount(chip.whole(), &mut self.shelf).ok()
    }
}

fn parts(s: &mut Shelf) -> Parts {
    (0..PARTS).map(|p| Sum::of(s.out(p))).collect()
}

/// So many games are counted.
fn played(s: &Shelf) -> u32 {
    Game::ALL.into_iter().flat_map(|g| s.records(g)).map(|r| r.played).sum()
}

impl Store for Games {
    type Medium = Chip;
    type State = Parts;

    fn begin(dice: &mut Dice) -> (Self, Chip, Parts) {
        let (chip, mut s) = (Chip::new(6), Self { shelf: Box::new(Shelf::new()) });
        let sure = parts(s.mount(&chip).expect("an empty chip").shelf);
        let mut truth = Truth::new(sure);
        for _ in 0..20 {
            s.work(&chip, dice, &mut truth);
        }
        (s, chip, truth.sure)
    }

    fn work(&mut self, m: &Chip, dice: &mut Dice, truth: &mut Truth<Parts>) {
        let Some(mut s) = self.mount(m) else { return };
        let mut now = 0;
        for _ in 0..3 {
            let (what, game) = (dice.below(6), if dice.below(2) == 0 { Game::Tiles } else { Game::Solitaire });
            s.shelf.open(game, dice.next());
            let before = played(s.shelf);
            match (what, &mut s.shelf.session) {
                (0, _) => s.shelf.restart(dice.next()),
                (1, _) => s.shelf.set_rule(game, dice.below(ROWS), dice.below(4) as u8),
                // To its end, which counts.
                (2, Session::Tiles(g)) => while tiles::Dir::ALL.into_iter().any(|d| g.slide(d).is_some()) {},
                (_, Session::Tiles(g)) => {
                    for _ in 0..1 + dice.below(9) {
                        _ = g.slide(tiles::Dir::ALL[dice.below(4)]);
                    }
                }
                (_, Session::Solitaire(g)) => _ = g.draw(),
                _ => {}
            }
            s.shelf.settle();
            s.shelf.keep();
            let counted = played(s.shelf) > before;
            while let Some(part) = s.shelf.next_news() {
                let part = usize::from(part);
                let mut next = truth.sure.clone();
                next[part] = Sum::of(s.shelf.out(part as u8));
                // A game must not be gone while its result is not there.
                let gone = part < SCORES && next[part].0 == 0;
                assert!(
                    !(counted && gone) || next[SCORES] == Sum::of(s.shelf.out(SCORES as u8)),
                    "a result may get lost"
                );
                now += 1 << 30;
                truth.begins(next);
                let written = s.written;
                s.work(now);
                if s.written == written {
                    return;
                }
                truth.done();
                if m.is_off() {
                    return;
                }
            }
        }
    }

    fn read(&mut self, m: &Chip) -> Result<Parts, String> {
        Ok(parts(self.mount(m).ok_or("cannot be opened")?.shelf))
    }
}
