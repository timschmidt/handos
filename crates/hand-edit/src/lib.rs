//! The editor of the small IDE for Rune on the device: text, highlighting,
//! help while typing, names to choose from, an outline, the picture, and files
//! with older versions and unsaved changes that survive a power cut.
//!
//! All memory comes from the caller. Nothing here needs Rune, so that a file
//! can be written and repaired without it.
//!
//! ```
//! use hand_edit::{Completer, Editor, Entry, Line, Memory, View};
//!
//! // On the device these are in PSRAM.
//! let (mut text, mut lines) = ([0; 4096], [Line::NEW; 200]);
//! let (mut undo, mut log) = ([0; 2048], [0; 512]);
//! let memory = Memory { text: &mut text, lines: &mut lines, undo: &mut undo, log: &mut log };
//! let mut ed = Editor::new(memory).unwrap();
//! let table = [Entry { path: "ui::toast", args: "(text)", gives: "", help: "One line for 2.5 s", method: false }];
//! ed.assist.modules = &["ui"];
//!
//! let (mut names, mut view) = (Completer::new(), View::new(40, 20));
//! for key in "fn hello\nui.to\nHi\n\n".chars() {
//!     match key {
//!         '\n' => names.enter(&mut ed, &table)?,
//!         key => ed.type_char(key)?,
//!     }
//!     names.start(&mut ed, &table);
//!     let rows = view.update(&mut ed);
//!     // hand_term::draw(&view.frame(&ed), rows, ...) draws only these.
//!     assert!(!rows.is_empty());
//! }
//! let all = ed.text().parts(0..ed.text().len()).concat();
//! assert_eq!(all, "fn hello(s) {\n    ui::toast(\"Hi\")\n}\n\n");
//! # Ok::<_, hand_edit::Full>(())
//! ```
//!
//! When nothing else is to be done, call [`Editor::work`] and
//! [`Completer::step`] with a budget of bytes until they are finished, and
//! after a pause in typing [`Project::flush`](project::Project::flush).
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod assist;
pub mod complete;
mod edit;
mod find;
pub mod lex;
mod log;
mod outline;
pub mod project;
mod text;
mod tidy;
mod undo;
mod view;

pub use assist::{Assist, symbol};
pub use complete::{Call, Choice, Completer, Entry, Sense, call, next_argument};
pub use edit::{Editor, MARKS, Mark, Memory, Move, RESERVE};
pub use find::Find;
pub use outline::{Item, Outline, Sort};
pub use text::{Full, Line, TEXT_MAX, Text};
pub use view::{Frame, View, style};
