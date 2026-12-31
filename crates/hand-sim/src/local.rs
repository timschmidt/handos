//! What the terminal can be connected to without a network: a program of the
//! PC, see `pty`, or something small that is part of this program, as in
//! `hand-web`.

use crate::card::Card;
use hand_fs::Volume;

/// Something with a terminal line. It ends with this value.
pub trait Local {
    /// What it has written since the last call; `None` after its end.
    fn read(&mut self) -> Option<Vec<u8>>;
    /// Types. Errors show as the end of the program.
    fn write(&mut self, bytes: &[u8], card: Option<&mut Volume<'static, Card>>);
    /// The terminal has so many columns and rows now.
    fn resize(&mut self, columns_rows: (usize, usize));
}

/// Starts one in a terminal of so many columns and rows; `None` if it does not start.
pub type Start = Box<dyn Fn((usize, usize)) -> Option<Box<dyn Local>>>;
