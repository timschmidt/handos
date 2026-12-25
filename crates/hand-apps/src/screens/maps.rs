//! `19-no-card`. The map itself is not built yet.

use crate::screen::{Cx, Nav, Screen};
use hand_ui::{Button, Ui, icons};

#[derive(Default)]
pub struct Maps;

impl Screen for Maps {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.maps);
        let mut used = ui.autofocus().empty(&icons::CARD_64, s.no_card, s.no_card_why, Some(s.show_overview));
        let mut bar = ui.bar();
        used |= bar.left(Button::only(&icons::LOCATE));
        used |= bar.left(Button::only(&icons::FIND));
        used |= bar.right(s.storage);
        if used {
            cx.toast(s.not_yet);
        }
        Nav::Stay
    }
}
