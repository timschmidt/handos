//! Games.

use hand_games::Shelf;

/// The games on this device. All that they need is in one place in memory,
/// where the screens play; the system stores what changed there.
pub trait Games {
    fn games(&self) -> &Shelf;
    fn games_mut(&mut self) -> &mut Shelf;
}
