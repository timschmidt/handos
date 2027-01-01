//! The words of another language, from a packed table into lent memory.
//!
//! English is part of the program: one struct with a field for each text, made
//! by [`words!`]. Another language is data: a [`Table`] with all texts in the
//! same order, which the crate `hand-languages` makes. [`load`] unpacks it once
//! and gives a struct like the English one, so the screens do not notice. A
//! text that the table lacks stays the English one.
//!
//! A table may be older or newer than the program, or damaged. It says how many
//! texts it has and the CRC-32 of the English ones it was made from, and is
//! refused if these are not the program's: words in the wrong places are worse
//! than English ones.
//!
//! **Why there is `unsafe` here,** and only here: a struct of 1,500 fields can
//! only be filled as one list of texts if it is looked at as one. The other way,
//! a line of code for each field, takes 19 KB of flash. What makes it sound is
//! in [`flat`]: the compiler checks that such a struct is made of nothing else.
#![no_std]

mod flat;
mod table;

pub use flat::{Words, count, texts};
pub use hand_books::inflate::SCRATCH;
pub use table::{AS_ENGLISH, BLOCK, Code, Form, HEAD, Hashes, MAGIC, Refused, Table, english, fits, load, needs};

// For `words!`, wherever it is used.
#[doc(hidden)]
pub use flat::made_of_words;
