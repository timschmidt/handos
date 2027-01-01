//! The switch that makes a record private, the same for all four kinds.

use super::Id;
use super::pin::what;
use crate::screen::{Cx, Message, Nav, Question};
use crate::services::{Lock, LockStyle, Record};
use hand_ui::{Menu, Str, Ui, icons, text};

/// The question whether to set a PIN first. No record has this number, and the
/// one above it is the shell's own question.
const NO_LOCK: u32 = u32::MAX - 1;

/// One that nobody has unlocked.
pub fn is_shut(cx: &Cx<'_>, kind: Record, id: u32) -> bool {
    !cx.sys.is_open(Lock::Notes) && cx.sys.is_private(kind, id) == Some(true)
}

/// Its page, or the one for the PIN before it.
pub fn open(cx: &Cx<'_>, kind: Record, id: u32, page: Id) -> Nav {
    if is_shut(cx, kind, id) { Nav::Go(Id::Pin, what::NOTES) } else { Nav::Go(page, id) }
}

/// The line of a list's menu. Where records are missing because they are locked,
/// it says how to get at them.
pub fn item(cx: &Cx<'_>, m: &mut Menu, kind: Record, command: u16) {
    let hides = !cx.sys.is_open(Lock::Notes) && cx.sys.hides(kind);
    m.item(if hides { cx.s.unlock_private } else { cx.s.private }, 'P', command);
}

/// Makes it private, or public again.
pub fn switch(cx: &mut Cx<'_>, kind: Record, id: u32) -> Nav {
    let s = cx.s;
    let on = cx.sys.is_private(kind, id) != Some(true);
    if on && cx.sys.lock_style() == LockStyle::Off {
        // It would only look as if it were kept from others.
        cx.ask(Question {
            id: NO_LOCK,
            head: s.no_lock_head,
            body: s.no_lock_why.into(),
            icon: Some(&icons::STATUS_LOCK),
            yes: s.set_a_lock,
        });
    } else if cx.sys.set_private(kind, id, on) {
        cx.toast(if on { s.now_private } else { s.no_longer_private });
    } else {
        return Nav::Go(Id::Pin, what::NOTES);
    }
    Nav::Stay
}

/// The same for the chosen one of a list, which may have none. While private
/// ones are locked the owner wants to see them first.
pub fn switch_in_list(cx: &mut Cx<'_>, kind: Record, id: Option<u32>) -> Nav {
    if !cx.sys.is_open(Lock::Notes) && cx.sys.hides(kind) {
        return Nav::Go(Id::Pin, what::NOTES);
    }
    id.map_or(Nav::Stay, |id| switch(cx, kind, id))
}

/// Where the answer to the question of [`switch`] leads.
pub fn answer(m: Message) -> Option<Nav> {
    (m == Message::Confirmed(NO_LOCK)).then_some(Nav::Go(Id::LockSetup, 0))
}

/// What the page of a locked one shows: it was open when the PIN was wanted
/// again.
pub fn shut_page(ui: &mut Ui<'_>, cx: &Cx<'_>) -> Nav {
    let s = cx.s;
    ui.title_back(s.private);
    let used = ui.autofocus().empty(&icons::LOCK, s.private, s.unlock_to_read, Some(s.unlock_word));
    if used { Nav::Go(Id::Pin, what::NOTES) } else { Nav::Stay }
}

/// The title of a record's page.
pub fn title(cx: &Cx<'_>, kind: Record, id: u32, name: &str) -> Str<40> {
    if cx.sys.is_private(kind, id) == Some(true) { text!("{name} · {}", cx.s.private) } else { name.into() }
}
