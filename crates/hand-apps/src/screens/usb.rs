//! `13-usb`: what the port does. The computer gets the card only on request.

use super::Id;
use super::card_reader::{self, BUILT};
use crate::screen::{Cx, Nav, Screen};
use crate::services::{Feature, System, UsbUse};
use hand_ui::{Button, Dialog, Key, Rect, Ui};

#[derive(Default)]
pub struct Usb {
    chosen: usize,
}

const USES: [UsbUse; 3] = [UsbUse::ChargeOnly, UsbUse::Developer, UsbUse::CardReader];

/// Those that this firmware has, by their places in [`USES`].
fn built(sys: &dyn System) -> impl DoubleEndedIterator<Item = usize> {
    (0..USES.len()).filter(|i| match USES[*i] {
        UsbUse::CardReader => card_reader::is_built(sys),
        u => sys.built(Feature::Usb(u)),
    })
}

/// Whether there is anything to choose. No firmware can do more than charge
/// without the card reader, so all of this is left out with it.
pub(crate) fn is_built(sys: &dyn System) -> bool {
    BUILT && built(sys).next().is_some()
}

impl Screen for Usb {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        if !BUILT {
            return;
        }
        let usual = built(cx.sys).find(|i| USES[*i] == UsbUse::default());
        self.chosen = usual.or(built(cx.sys).next()).unwrap_or(0);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        if !BUILT {
            return Nav::Back;
        }
        let s = cx.s;
        // The keys change the choice while Enter stays with the button.
        if ui.key(Key::Up) {
            self.chosen = built(cx.sys).rfind(|i| *i < self.chosen).unwrap_or(self.chosen);
        } else if ui.key(Key::Down) {
            self.chosen = built(cx.sys).find(|i| *i > self.chosen).unwrap_or(self.chosen);
        }
        let d = Dialog { head: s.usb, room: 38 * built(cx.sys).count() as i32 - 2, ..Dialog::default() };
        let used = ui.dialog(&d, &[Button::new(s.cancel), Button::new(s.use_it).enter()], |ui, r| {
            for (row, i) in built(cx.sys).enumerate() {
                let (name, note) = s.usb_uses[i];
                let r = Rect::new(r.x + 6, r.y - 9 + 38 * row as i32, r.w - 12, 38);
                if ui.option(r, name, note, i == self.chosen).clicked {
                    self.chosen = i;
                }
            }
        });
        if used == Some(1) {
            cx.sys.set_usb(USES[self.chosen]);
            if USES[self.chosen] == UsbUse::CardReader {
                return Nav::Go(Id::CardReader, 0);
            }
        }
        if used.is_some() || ui.key(Key::Backspace) { Nav::Back } else { Nav::Stay }
    }

    fn is_sheet(&self) -> bool {
        true
    }
}
