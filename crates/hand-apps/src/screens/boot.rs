//! `01-boot`: shown during the panel's one factory refresh.

use super::Id;
use crate::screen::{Cx, Message, Nav, Notice, Screen};
use crate::services::Lock;
use hand_ui::font::{NUM26, SMALL};
use hand_ui::{Ink, Rect, Ui, draw_progress, icons};

#[derive(Default)]
pub struct Boot;

impl Screen for Boot {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let c = &mut ui.c;
        c.image(52, 66, &icons::HAND_128, Ink::Black);
        c.text_centre(120, 214, cx.s.home, &NUM26, Ink::Black);
        c.text_centre(120, 246, cx.sys.version(), &SMALL, Ink::Black);
        draw_progress(c, Rect::new(60, 282, 120, 8), i32::from(cx.sys.started()), 100);
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Notice(Notice::Started) if cx.sys.is_open(Lock::Device) => Nav::Home,
            // Whoever switches it off and on has not typed the PIN yet.
            Message::Notice(Notice::Started) => Nav::Replace(Id::Lock, 0),
            _ => Nav::Stay,
        }
    }

    fn is_alone(&self) -> bool {
        true
    }
}
