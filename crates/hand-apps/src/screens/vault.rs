//! `63-vault`: one-time codes, logins and keys behind the PIN.

use super::Id;
use super::pin::what;
use crate::screen::{Cx, Nav, Screen};
use crate::services::Lock;
use hand_ui::font::{NUM26, SMALL, UI_BOLD};
use hand_ui::{
    BAR_TOP, Button, CONTENT, Ink, ListEvent, ListState, Rect, Row, Str, Ui, draw_progress, draw_row, icons,
};

#[derive(Default)]
pub struct Vault {
    tab: usize,
    lists: [ListState; 3],
}

impl Vault {
    fn copy(&self, cx: &mut Cx<'_>) {
        let i = self.lists.get(self.tab).map_or(0, ListState::sel);
        match self.tab {
            0 => {
                // The space is for the eye only.
                let mut digits: Str<256> = Str::new();
                let code = cx.sys.code(i).unwrap_or_default();
                code.digits.chars().filter(char::is_ascii_digit).for_each(|c| digits.push(c));
                cx.copy_secret(&digits);
            }
            1 if cx.sys.login(i).is_some() => {
                let s = cx.sys.reveal(false, i);
                cx.copy_secret(&s);
            }
            // The public half is no secret.
            2 if cx.sys.key(i).is_some() => {
                let s = cx.sys.reveal(true, i);
                cx.copy_secret(&s);
            }
            _ => {}
        }
    }
}

impl Screen for Vault {
    /// Argument: the tab.
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.tab = (arg as usize).min(2);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.vault);
        if !cx.sys.is_open(Lock::Vault) {
            let open = ui.empty(&icons::APP_VAULT, s.vault_closed, s.vault_closed_why, Some(s.unlock_word));
            return if open { Nav::Go(Id::Pin, what::VAULT) } else { Nav::Stay };
        }
        let area = Rect::new(0, CONTENT.y + 26, CONTENT.w, CONTENT.h - 26);
        ui.tabs(CONTENT.y, &s.vault_tabs, &mut self.tab, area);
        self.tab = self.tab.min(2);
        let list = &mut self.lists[self.tab];
        let mut open = None;
        if self.tab == 0 {
            // They run down while one looks at them.
            ui.wake_at(ui.now + 1000);
            let count = (0..).take_while(|i| cx.sys.code(*i).is_some()).count();
            let area = Rect::new(0, CONTENT.y + 30, CONTENT.w, BAR_TOP - CONTENT.y - 30);
            open = ui.autofocus().list(area, 58, count, list, |c, r, i, on| {
                let Some(code) = cx.sys.code(i) else { return };
                let y = r.y + 2;
                c.fill(r, Ink::White);
                c.text_fit(8, y + 6, 120, &code.title, &UI_BOLD, Ink::Black);
                c.text_fit(8, y + 24, 126, &code.sub, &SMALL, Ink::Black);
                c.text_right(232, y + 7, &code.digits, &NUM26, Ink::Black);
                draw_progress(c, Rect::new(140, y + 36, 92, 6), code.left.into(), code.period.into());
                c.dots(8, y + 52, 224, Ink::Black);
                if on {
                    c.invert(Rect::new(0, r.y - 1, r.w, 55));
                }
            });
        } else {
            let get = |i| if self.tab == 1 { cx.sys.login(i) } else { cx.sys.key(i) };
            let count = (0..).take_while(|i| get(*i).is_some()).count();
            let event = ui.autofocus().list(area, 34, count, list, |c, r, i, on| {
                if let Some(e) = get(i) {
                    draw_row(c, r, &Row::new(&e.title).second(&e.sub).bold().chevron(), on);
                }
            });
            if matches!(event, Some(ListEvent::Open(_))) {
                cx.toast(s.not_yet);
            }
        }
        let mut bar = ui.bar();
        // A code is there to be copied.
        let copy = bar.left(s.copy) || matches!(open, Some(ListEvent::Open(_)));
        if bar.left(s.new) {
            cx.toast(s.not_yet);
        }
        if bar.right(Button::new(s.lock).icon(&icons::LOCK)) {
            cx.sys.close(Lock::Vault);
        }
        if copy {
            self.copy(cx);
        }
        Nav::Stay
    }
}
