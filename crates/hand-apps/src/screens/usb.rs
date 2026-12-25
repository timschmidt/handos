//! `13-usb`: what the port does. The computer gets the card only on request.

use crate::screen::{Cx, Nav, Screen};
use crate::services::UsbUse;
use hand_ui::{Button, Dialog, Key, Rect, Ui};

#[derive(Default)]
pub struct Usb {
    chosen: usize,
}

const USES: [UsbUse; 3] = [UsbUse::ChargeOnly, UsbUse::Developer, UsbUse::CardReader];

impl Screen for Usb {
    fn open(&mut self, _: &mut Cx<'_>, _: u32) {
        self.chosen = USES.iter().position(|u| *u == UsbUse::default()).unwrap_or(0);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        // The keys change the choice while Enter stays with the button.
        if ui.key(Key::Up) {
            self.chosen = self.chosen.saturating_sub(1);
        } else if ui.key(Key::Down) {
            self.chosen = (self.chosen + 1).min(USES.len() - 1);
        }
        let d = Dialog { head: s.usb, room: 112, ..Dialog::default() };
        let used = ui.dialog(&d, &[Button::new(s.cancel), Button::new(s.use_it).enter()], |ui, r| {
            for (i, (name, note)) in s.usb_uses.iter().enumerate() {
                let r = Rect::new(r.x + 6, r.y - 9 + 38 * i as i32, r.w - 12, 38);
                if ui.option(r, name, note, i == self.chosen).clicked {
                    self.chosen = i;
                }
            }
        });
        if used == Some(1) {
            cx.sys.set_usb(USES[self.chosen]);
        }
        if used.is_some() || ui.key(Key::Backspace) { Nav::Back } else { Nav::Stay }
    }

    fn is_sheet(&self) -> bool {
        true
    }
}
