//! `hand-ui`: the interface toolkit of HandOS.
//!
//! It draws the design packet's interface on a 240 × 320 one-bit screen and
//! turns keys and touches into actions. No allocation, no hardware, no
//! `unsafe`. Sizes and times come from `design/tokens.toml`.
//!
//! From the bottom up:
//!
//! - [`Surface`] is where pixels go; [`Panel`] is the display driver's frame.
//! - [`Canvas`] draws shapes, [`Fill`]s, [`Image`]s and text in a [`Font`].
//! - [`Keyboard`] and [`Touch`] turn switches and finger positions into
//!   [`Key`]s and [`Gesture`]s.
//! - [`Ui`] is one pass over a screen, for an event or for drawing. Widgets
//!   are its methods:
//!
//! ```
//! # use hand_ui::*;
//! # struct App { list: ListState, on: bool }
//! # impl App {
//! fn view(&mut self, ui: &mut Ui<'_>) {
//!     ui.title("Settings");
//!     let mut area = CONTENT;
//!     let wifi = Row::new("Wi-Fi").second("Attic").toggle(self.on);
//!     if ui.row(area.take_top(33), &wifi).clicked {
//!         self.on = !self.on;
//!     }
//!     let names = ["Display", "Power", "Storage"];
//!     let opened = ui.autofocus().list(area, 33, names.len(), &mut self.list, |c, r, i, sel| {
//!         draw_row(c, r, &Row::new(names[i]).chevron(), sel);
//!     });
//!     if let Some(ListEvent::Open(i)) = opened { /* go there */ }
//!     let mut bar = ui.bar();
//!     if bar.left("New") { /* act */ }
//! }
//! # }
//! ```
#![no_std]
#![forbid(unsafe_code)]

/// Sizes, times and grey levels from `design/tokens.toml`.
pub mod tokens {
    include!(concat!(env!("OUT_DIR"), "/tokens.rs"));
}

pub mod canvas;
pub mod edit;
pub mod font;
pub mod geom;
pub mod image;
pub mod keys;
pub mod string;
pub mod surface;
pub mod tools;
pub mod touch;
pub mod ui;
pub mod widgets;

pub use canvas::{Canvas, Fill, Ink};
pub use edit::Edit;
pub use font::Font;
pub use geom::{Point, Rect};
pub use image::{Image, icons};
pub use keys::{Key, Keyboard, Mode, Press, Switch};
pub use string::{Str, TextBuf, splice};
pub use surface::{Extent, Panel, Sideways, Surface, Told, WORDS};
pub use tools::{Refused, TEXT_ROOM, TextTools};
pub use touch::{Dir, Gesture, Touch};
pub use ui::{BAR_TOP, CONTENT, Done, Input, Maker, Movement, Request, Response, SCREEN, TextNews, Ui, UiState};
pub use widgets::*;
