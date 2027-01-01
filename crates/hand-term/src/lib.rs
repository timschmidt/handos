//! The terminal of HandOS: an xterm subset for a one-bit panel.
//!
//! ```
//! use hand_term::*;
//!
//! // On the device these three live in PSRAM.
//! let mut cells = [Cell::BLANK; cells_for(40, 21)];
//! let mut marks = [Marked::FREE; 64];
//! let mut history = [0u8; 8192];
//! let memory = Memory { cells: &mut cells, marks: &mut marks, history: &mut history };
//! let mut term = Terminal::new(memory, 40, 21).unwrap();
//!
//! term.feed(b"\x1b[1mhello\x1b[m\r\n"); // from the other side
//! let _to_send = term.replies(); // answers, if any
//! term.clear_replies();
//! let _to_send = term.key(Key::Up, Mods::NONE); // a key
//!
//! let mut pixels = [0u8; 240 / 8 * 252];
//! let mut surface = Bitmap::new(&mut pixels, 240, 252).unwrap();
//! let changed = term.take_damage();
//! term.draw(changed, &Look::new(&F6X12, 0, 0), &mut surface);
//! ```
//!
//! - [`Terminal`]: bytes in, screen, scrollback and answers out.
//! - [`Key`], [`Mods`]: keys to bytes, and pasting.
//! - [`Unit`]: selecting and copying.
//! - [`Look`], [`Surface`], [`Face`]: drawing.
//! - [`color`]: how colours become ink.
//! - [`telnet`]: the orders between the letters of a connection without SSH.
//!
//! The control sequences are parsed by the `vte` crate. The terminfo entry is
//! in `terminfo/handos.ti`; see [`TERM`] for the name to announce.
//!
//! Not supported: mouse reports, left and right margins, double-size lines,
//! 132-column switching, VT52 mode, selective erase, national character sets,
//! pictures, 8-bit control characters, and programs reading the clipboard, the
//! title or the palette.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod cell;
pub mod color;
mod compose;
mod draw;
mod font;
mod grid;
mod history;
mod keys;
mod select;
mod shapes;
pub mod telnet;
mod term;
mod width;

pub use cell::{Cell, MAX_COLS, MAX_ROWS, Marked, ROW_MARKS, Row, Style};
pub use draw::{Bitmap, CursorLook, Grid, Look, Surface, draw};
pub use font::{F4X8, F5X8, F6X12, F8X16, FACES, Face, Glyph, MAX_HEIGHT};
pub use history::RECORD_MAX;
pub use keys::{Bytes, Key, Mods, encode};
pub use select::Unit;
pub use term::{
    BadSize, Cursor, CursorShape, Events, KeyModes, MARKS_MAX, MIN_SIZE, Memory, REPLY_MAX, Rows, TITLE_MAX, Terminal,
    cells_for,
};
pub use width::width;

/// The terminal type to announce to a host that is not known to have our own
/// entry.
pub const TERM: &str = "xterm-256color";
