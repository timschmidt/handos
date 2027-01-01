//! The packet's components (`design/tools/ui.py` is the reference drawing).
//!
//! Widgets that react are methods of [`Ui`](crate::Ui); parts that only draw
//! are functions on a [`Canvas`](crate::Canvas), for use inside list rows and
//! an app's own controls.

mod bars;
mod controls;
mod field;
mod list;
mod sheets;

pub use bars::{Bar, Status, draw_battery, draw_status, signal_bars};
pub(crate) use controls::Size;
pub use controls::{
    Button, CodeKey, StripKey, draw_check, draw_keycap, draw_option, draw_popup, draw_progress, draw_radio,
    draw_switch, popup_in,
};
pub use field::Page;
pub use list::{ListEvent, ListState, Row, draw_row, draw_scrollbar};
pub use sheets::{
    BANNER_H, Banner, Dialog, MENU_MAX, Menu, MenuEvent, Place, Sign, Signs, Symbol, Symbols, draw_toast, toast_height,
};
