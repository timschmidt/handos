//! `88l` to `88o`: a computer gets the card as a USB drive, and HandOS takes it
//! back.

use crate::screen::{Cx, Message, Nav, Question, Screen};
use crate::services::{CardUse, Feature, Health, Lent, Part, Request, System, UsbUse};
use crate::strings::size;
use hand_ui::font::{UI, UI_BOLD};
use hand_ui::tokens::layout::ROW_COMPACT;
use hand_ui::{BAR_TOP, Button, CONTENT, Ink, Rect, Row, Str, Ui, draw_row, icons};

/// Without it the page is empty, and nothing leads to it.
pub(super) const BUILT: bool = cfg!(feature = "card-reader");

/// Whether this firmware can do it.
pub(crate) fn is_built(sys: &dyn System) -> bool {
    BUILT && sys.built(Feature::Usb(UsbUse::CardReader))
}

/// For how many milliseconds a computer has done nothing with the card. None if
/// it has none. A lock takes the card away from it, so the device must not lock
/// by itself in the middle of its work: see [`crate::Shell`].
pub(crate) fn quiet(sys: &dyn System) -> Option<u64> {
    match sys.lent() {
        Lent::Used { quiet, .. } if BUILT => Some(u64::from(quiet) * 1000),
        Lent::Closing | Lent::Waiting | Lent::Ending if BUILT => Some(0),
        _ => None,
    }
}

#[derive(Default)]
pub struct CardReader;

/// A line in bold and a paragraph below it, above `bottom`. Returns where the next may begin.
fn section(ui: &mut Ui<'_>, y: i32, head: &str, note: &str, bottom: i32) -> i32 {
    ui.c.label(8, y, 224, head, &UI_BOLD, Ink::Black);
    ui.c.prose((8, y + 20), 224, 16, note, &UI, Ink::Black, bottom)
}

impl CardReader {
    /// What it is, and the button that begins. Above it, how it was the last time.
    fn rest(ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let mut y = CONTENT.y + 10;
        if let Lent::Over(why, health) = cx.sys.lent() {
            if matches!(health, Health::Unfinished | Health::Faults | Health::Missing) {
                ui.c.image(212, y - 2, &icons::ALERT, Ink::Black);
            }
            y = section(ui, y, s.lend_over[why as usize], s.lend_health[health as usize], 150) + 8;
            ui.c.hline(0, y, CONTENT.w);
            y += 10;
        }
        for (why, room) in s.lend_why.iter().zip([60, 0]) {
            y = ui.c.prose((8, y), 224, 16, why, &UI, Ink::Black, BAR_TOP - room) + 8;
        }
        let start = Button::new(s.lend_start).enter();
        let card_use = cx.sys.card_use();
        let start = match card_use {
            _ if !cx.sys.on_usb() => start.disabled(s.lend_cable),
            // One that we cannot read, a computer may.
            CardUse::Unreadable => start,
            CardUse::Closing | CardUse::Formatting => start.disabled(s.working),
            _ if !cx.sys.has(Part::Card) => start.disabled(s.free_of[1]),
            _ => start,
        };
        if ui.bar().left(start) {
            match card_use {
                CardUse::Held(why) => cx.toast(why),
                _ => cx.sys.request(Request::CardToUsb),
            }
        }
        Nav::Stay
    }
}

impl Screen for CardReader {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        if !BUILT {
            return Nav::Back;
        }
        let s = cx.s;
        ui.title_back(s.card_reader);
        let lent = cx.sys.lent();
        let place = match lent {
            Lent::Rest | Lent::Over(..) => return Self::rest(ui, cx),
            Lent::Closing => 0,
            Lent::Waiting => 1,
            Lent::Used { .. } => 2,
            Lent::Ending => 3,
        };
        let (head, note) = s.lend_states[place];
        let y =
            section(ui, CONTENT.y + 10, head, note, BAR_TOP - if place == 2 { 2 * ROW_COMPACT + 10 } else { 3 }) + 8;
        let mut has_written = false;
        if let Lent::Used { read, written, .. } = lent {
            has_written = written > 0;
            ui.c.hline(0, y, CONTENT.w);
            for (i, (name, kb)) in s.lend_moved.iter().zip([read, written]).enumerate() {
                let r = Rect::new(0, y + 1 + i as i32 * ROW_COMPACT, CONTENT.w, ROW_COMPACT);
                let n: Str<12> = size(u64::from(kb) * 1000);
                draw_row(&mut ui.c, r, &Row::new(name).value(&n), false);
            }
        }
        let end = Button::new(s.lend_end);
        let can = matches!(lent, Lent::Waiting | Lent::Used { .. });
        if ui.bar().left(if can { end } else { end.disabled(s.working) }) {
            if has_written {
                let (head, body, yes) = (s.lend_end_head, s.lend_end_ask.into(), s.lend_end_yes);
                cx.ask(Question { id: 0, head, body, icon: Some(&icons::ALERT), yes });
            } else {
                cx.sys.request(Request::CardFromUsb);
            }
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if matches!(m, Message::Confirmed(_)) {
            cx.sys.request(Request::CardFromUsb);
        }
        Nav::Stay
    }
}
