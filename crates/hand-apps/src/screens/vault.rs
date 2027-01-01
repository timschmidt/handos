//! `63-vault`: one-time codes, logins and keys behind the PIN; one entry,
//! its editor, and the sheet that makes passwords.

use super::parts::{restore_list, save_list};
use super::pin::what;
use super::{Id, exchange};
use crate::screen::{Cx, Gone, Message, Nav, Question, Reply, Resume, Screen};
use crate::services::{Lock, NotKept, OTP_LETTERS, Piece, Recipe, SecretKind};
use hand_ui::font::{NUM26, SMALL, SMALL_BOLD, TERM6, UI, UI_BOLD};
use hand_ui::{
    BAR_TOP, Button, CONTENT, Dialog, Edit, Ink, Key, ListEvent, ListState, Menu, Rect, Row, Str, Ui, draw_progress,
    draw_row, icons, text,
};

/// Longest part that is shown or copied.
type Long = Str<512>;

fn part(cx: &Cx<'_>, id: u32, what: Piece) -> Long {
    let mut s = Long::new();
    cx.sys.reveal(id, what, &mut s);
    s
}

/// The locked vault. True if it is to be opened.
pub fn closed(ui: &mut Ui<'_>, cx: &Cx<'_>) -> bool {
    let s = cx.s;
    ui.empty(&icons::APP_VAULT, s.vault_closed, s.vault_closed_why, Some(s.unlock_word))
}

fn copy_part(cx: &mut Cx<'_>, id: u32, what: Piece) {
    let mut s = part(cx, id, what);
    if s.is_empty() {
        // Neither forget what is on the clipboard, nor say that it is copied.
        cx.toast(cx.s.nothing_to_copy);
    } else if matches!(what, Piece::Password | Piece::Notes) {
        cx.copy_secret(&s);
    } else {
        cx.copy(&s);
    }
    s.wipe();
}

fn copy_code(cx: &mut Cx<'_>, id: u32) {
    // The space is for the eye only.
    let mut digits: Str<12> = Str::new();
    cx.sys.code(id).unwrap_or_default().digits.chars().filter(char::is_ascii_digit).for_each(|c| digits.push(c));
    if digits.is_empty() {
        return cx.toast(cx.s.nothing_to_copy);
    }
    cx.copy_secret(&digits);
}

fn ask_delete(cx: &mut Cx<'_>, id: u32) {
    let title = cx.sys.secret_by_id(id).unwrap_or_default().title;
    let [before, after] = cx.s.delete_secret_ask;
    let body = text!("{before}{title}{after}");
    let q = Question { id, head: cx.s.delete_secret, body, icon: None, yes: cx.s.delete };
    cx.ask_quietly(q, cx.s.delete_secret_said);
}

/// Argument of [`Id::SecretEdit`] for a new entry; for others it is the id.
fn new_of(kind: SecretKind) -> u32 {
    NEW | kind as u32
}
const NEW: u32 = 1 << 31;

const KINDS: [SecretKind; 3] = [SecretKind::Code, SecretKind::Login, SecretKind::Key];

#[derive(Default)]
pub struct Vault {
    tab: usize,
    lists: [ListState; 3],
}

impl Vault {
    fn id(&self, cx: &Cx<'_>) -> Option<u32> {
        cx.sys.secret(self.tab, self.lists.get(self.tab)?.sel()).map(|s| s.id)
    }
}

impl Screen for Vault {
    /// Argument: the tab.
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.tab = (arg as usize).min(2);
    }

    fn save(&self) -> Resume {
        save_list(&self.lists[self.tab.min(2)], self.tab as u32, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.tab = (r.0[2] as usize).min(2);
        self.lists[self.tab] = restore_list(r);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.vault);
        if !cx.sys.is_open(Lock::Vault) {
            return if closed(ui, cx) { Nav::Go(Id::Pin, what::VAULT) } else { Nav::Stay };
        }
        let area = Rect::new(0, CONTENT.y + 26, CONTENT.w, CONTENT.h - 26);
        ui.tabs(CONTENT.y, &s.vault_tabs, &mut self.tab, area);
        self.tab = self.tab.min(2);
        let tab = self.tab;
        let count = cx.sys.secrets(tab);
        let list = &mut self.lists[tab];
        if count == 0 {
            ui.empty(&icons::APP_VAULT, s.no_secrets[tab], s.no_secrets_why, None);
        }
        let event = if tab == 0 {
            // They run down while one looks at them.
            ui.wake_at(ui.now + 1000);
            let area = Rect::new(0, CONTENT.y + 30, CONTENT.w, BAR_TOP - CONTENT.y - 30);
            ui.autofocus().list(area, 58, count, list, |c, r, i, on| {
                let Some(e) = cx.sys.secret(0, i) else { return };
                let code = cx.sys.code(e.id).unwrap_or_default();
                let y = r.y + 2;
                c.fill(r, Ink::White);
                c.label(8, y + 6, 120, &e.title, &UI_BOLD, Ink::Black);
                c.label(8, y + 24, 126, &e.sub, &SMALL, Ink::Black);
                if code.digits.is_empty() {
                    c.label_right(232, y + 13, 224, s.not_a_code, &SMALL, Ink::Black);
                }
                let x = 232 - NUM26.width(&code.digits);
                c.quiet_text(x, y + 7, &code.digits, &NUM26, Ink::Black);
                // Level with the second line, and so said last.
                c.tell_hidden(Rect::new(x, y + 24, 232 - x, 9), &code.digits, false);
                draw_progress(c, Rect::new(140, y + 36, 92, 6), code.left.into(), code.period.into());
                c.dots(8, y + 52, 224, Ink::Black);
                if on {
                    c.invert(Rect::new(0, r.y - 1, r.w, 55));
                }
            })
        } else {
            ui.autofocus().list(area, 34, count, list, |c, r, i, on| {
                if let Some(e) = cx.sys.secret(tab, i) {
                    draw_row(c, r, &Row::new(&e.title).second(&e.sub).bold().chevron(), on);
                }
            })
        };
        let open = matches!(event, Some(ListEvent::Open(_)));
        let id = self.id(cx);
        let mut nav = Nav::Stay;
        let mut bar = ui.bar();
        let copy = bar.left(s.copy);
        if bar.left(s.new) {
            nav = Nav::Go(Id::SecretEdit, new_of(KINDS[tab]));
        }
        if bar.right(Button::new(s.lock).icon(&icons::LOCK)) {
            cx.lock_vault();
        }
        match (id, tab) {
            // A code is there to be copied.
            (Some(id), 0) if copy || open => copy_code(cx, id),
            (Some(id), _) if open => nav = Nav::Go(Id::Secret, id),
            (Some(id), 1) if copy => {
                let note = cx.sys.secret_by_id(id).is_some_and(|e| e.kind == SecretKind::Note);
                copy_part(cx, id, if note { Piece::Notes } else { Piece::Password });
            }
            // The public half is no secret.
            (Some(id), _) if copy => copy_part(cx, id, Piece::PublicKey),
            (None, _) if copy => cx.toast(s.nothing_to_copy),
            _ => {}
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        if !cx.sys.is_open(Lock::Vault) {
            return;
        }
        m.item(s.new, 'N', 0).item(s.new_secret_note, 'O', 3);
        if self.id(cx).is_some() {
            m.group().item(s.edit, 'E', 1).item(s.delete_secret, 'T', 2);
        }
        if exchange::works(cx) {
            m.group().item(s.export, 'X', 4);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let id = self.id(cx);
        match (m, id) {
            (Message::Command(0), _) => return Nav::Go(Id::SecretEdit, new_of(KINDS[self.tab.min(2)])),
            (Message::Command(3), _) => {
                // There it is listed, so there one comes back to.
                self.tab = 1;
                return Nav::Go(Id::SecretEdit, new_of(SecretKind::Note));
            }
            (Message::Command(4), _) => return Nav::Go(Id::VaultOut, 0),
            (Message::Command(1), Some(id)) => return Nav::Go(Id::SecretEdit, id),
            (Message::Command(2), Some(id)) => ask_delete(cx, id),
            (Message::Confirmed(id), _) => {
                cx.sys.trash_secret(id);
                cx.toast_undo(cx.s.secret_deleted, Gone::Secret(id));
            }
            _ => {}
        }
        Nav::Stay
    }
}

/// One entry. Argument: its id.
#[derive(Default)]
pub struct Secret {
    id: u32,
    /// The password is to be seen.
    shown: bool,
}

impl Screen for Secret {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.id = arg;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let Some(e) = cx.sys.secret_by_id(self.id) else {
            ui.title_back(s.vault);
            let open = !cx.sys.is_open(Lock::Vault) && closed(ui, cx);
            return if open { Nav::Go(Id::Pin, what::VAULT) } else { Nav::Stay };
        };
        ui.title_back(&e.title);
        let mut y = CONTENT.y + 6;
        // `value` is seen, `secret` only told to a screen reader.
        let row = |ui: &mut Ui<'_>, y: &mut i32, label: &str, value: &str, secret: Option<&str>| {
            if value.is_empty() {
                return false;
            }
            ui.c.label(8, *y + 9, 224, label, &SMALL_BOLD, Ink::Black);
            if let Some(secret) = secret {
                ui.c.quiet_fit(74, *y + 9, 158, value, &UI, Ink::Black);
                ui.c.tell_hidden(Rect::new(74, *y + 9, 158, 9), secret, true);
            } else {
                ui.c.label(74, *y + 9, 158, value, &UI, Ink::Black);
            }
            ui.c.dots(8, *y + 27, 224, Ink::Black);
            *y += 28;
            // A tap copies it: the shortest way into another app.
            ui.touched(Rect::new(0, *y - 28, 240, 28)).clicked
        };
        let mut nav = Nav::Stay;
        let labels = &s.secret_fields;
        if e.kind != SecretKind::Key && row(ui, &mut y, labels[Piece::User as usize], &e.sub, None) {
            copy_part(cx, self.id, Piece::User);
        }
        let mut password = part(cx, self.id, Piece::Password);
        let secret = !password.is_empty();
        if secret {
            let dots = if self.shown { password.as_str() } else { "••••••••" };
            if row(ui, &mut y, labels[Piece::Password as usize], dots, Some(&password)) {
                copy_part(cx, self.id, Piece::Password);
            }
        }
        password.wipe();
        if let Some(code) = cx.sys.code(self.id) {
            ui.wake_at(ui.now + 1000);
            if row(ui, &mut y, labels[Piece::Otp as usize], &code.digits, Some(&code.digits)) {
                copy_code(cx, self.id);
            }
            draw_progress(&mut ui.c, Rect::new(150, y - 20, 82, 6), code.left.into(), code.period.into());
        }
        let mut bad = part(cx, self.id, Piece::Otp);
        if !bad.is_empty() && row(ui, &mut y, labels[Piece::Otp as usize], s.not_a_code, None) {
            nav = Nav::Go(Id::SecretEdit, self.id);
        }
        bad.wipe();
        let address = part(cx, self.id, Piece::Address);
        if row(ui, &mut y, labels[Piece::Address as usize], &address, None) {
            cx.copy(&address);
        }
        let key = part(cx, self.id, Piece::PublicKey);
        if !key.is_empty() {
            ui.c.label(8, y + 9, 224, s.for_server, &SMALL_BOLD, Ink::Black);
            for (i, line) in TERM6.lines(&key, 224).take(6).enumerate() {
                ui.c.quiet_text(8, y + 26 + 13 * i as i32, line, &TERM6, Ink::Black);
            }
            ui.c.tell_hidden(Rect::new(8, y + 26, 224, 74), &key, true);
            y += 110;
        }
        let mut notes = part(cx, self.id, Piece::Notes);
        if !notes.is_empty() {
            let area = Rect::new(8, y + 9, 224, BAR_TOP - y - 12);
            for (i, line) in UI.lines(&notes, 224).enumerate() {
                ui.clipped(area, |ui| ui.c.quiet_text(8, y + 9 + 16 * i as i32, line, &UI, Ink::Black));
            }
            ui.c.tell_hidden(area, &notes, true);
        }
        notes.wipe();

        let mut bar = ui.bar();
        if (secret || !key.is_empty()) && bar.left(Button::new(s.copy).enter()) {
            copy_part(cx, self.id, if secret { Piece::Password } else { Piece::PublicKey });
        }
        if secret && bar.left(if self.shown { s.hide_word } else { s.show_word }) {
            self.shown = !self.shown;
        }
        if bar.right(s.edit) {
            nav = Nav::Go(Id::SecretEdit, self.id);
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if cx.sys.is_open(Lock::Vault) {
            m.item(cx.s.edit, 'E', 0).item(cx.s.delete_secret, 'T', 1);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(0) => return Nav::Go(Id::SecretEdit, self.id),
            Message::Command(_) => ask_delete(cx, self.id),
            Message::Confirmed(id) => {
                cx.sys.trash_secret(id);
                cx.toast_undo(cx.s.secret_deleted, Gone::Secret(id));
                return Nav::Back;
            }
            _ => {}
        }
        Nav::Stay
    }
}

/// The texts that each kind has, in order.
fn pieces(kind: SecretKind, new: bool) -> &'static [Piece] {
    match kind {
        SecretKind::Code => &[Piece::Title, Piece::User, Piece::Otp],
        // The rest of a key is made, not typed.
        SecretKind::Key => &[Piece::Title],
        SecretKind::Note => &[Piece::Title, Piece::Notes],
        _ if new => &[Piece::Title, Piece::User, Piece::Password, Piece::Address, Piece::Notes],
        _ => &[Piece::Title, Piece::User, Piece::Password, Piece::Address, Piece::Otp, Piece::Notes],
    }
}

/// Argument: an entry's id, or a kind for a new one.
#[derive(Default)]
pub struct SecretEdit {
    id: u32,
    kind: SecretKind,
    /// It was not there before this form.
    new: bool,
    edits: [Edit; 6],
    /// The texts are in the draft. They come only once the vault is open.
    begun: bool,
    /// The form goes on after something else was on the screen.
    again: bool,
    /// The title is only there because an entry has to have one.
    untitled: bool,
    /// What is typed was stored, or thrown away.
    settled: bool,
}

/// What is wrong with a text that is no secret of a code.
fn bad_otp(cx: &mut Cx<'_>) {
    let (mut wrong, mut letters) = (None, OTP_LETTERS);
    if let Some(t) = cx.sys.secret_draft(Piece::Otp)
        && !t.text().contains(':')
    {
        let fits = |c: &char| c.is_ascii_alphabetic() || matches!(c, '2'..='7' | ' ' | '-' | '=');
        wrong = t.text().trim().chars().find(|c| !fits(c));
        letters = t.text().chars().filter(char::is_ascii_alphanumeric).count();
    }
    match wrong {
        Some(c) => {
            let [a, b] = cx.s.bad_letter;
            cx.toast_quietly(&text!("{a}{c}{b}") as &Str<96>, cx.s.bad_letter_said);
        }
        None if letters < OTP_LETTERS => cx.toast(cx.s.short_otp),
        None => cx.toast(cx.s.bad_otp),
    }
}

/// Makes the key whose name was typed. Kept as it stands, the form would be an
/// entry with a title and no key in it.
fn make_key(cx: &mut Cx<'_>) -> Result<u32, NotKept> {
    let name: Str<96> = cx.sys.secret_draft(Piece::Title).map_or_else(Str::new, |t| t.text().trim().into());
    if name.is_empty() {
        return Err(NotKept::NoTitle);
    }
    let id = cx.sys.make_key(&name).ok_or(NotKept::Failed)?;
    cx.sys.drop_draft();
    Ok(id)
}

impl SecretEdit {
    fn begin(&mut self, cx: &mut Cx<'_>) {
        self.begun = true;
        if self.id != 0 {
            self.kind = cx.sys.secret_by_id(self.id).unwrap_or_default().kind;
        }
        cx.sys.edit_secret(self.id, self.kind, self.again);
        if core::mem::take(&mut self.untitled)
            && let Some(t) = cx.sys.secret_draft(Piece::Title).filter(|t| t.text() == cx.s.no_title)
        {
            t.splice(0..t.text().len(), "");
        }
        for (e, p) in self.edits.iter_mut().zip(pieces(self.kind, self.new)) {
            *e = cx.sys.secret_draft(*p).map_or(Edit::default(), |t| Edit::at_end(t.text()));
        }
    }

    /// Stores what is typed. False if something is still wrong with it.
    fn keep(&mut self, cx: &mut Cx<'_>, as_it_is: bool) -> bool {
        let kept = if self.new && self.kind == SecretKind::Key { make_key(cx) } else { cx.sys.keep_draft(as_it_is) };
        match kept {
            Ok(id) => (self.id, self.settled) = (id, true),
            Err(NotKept::BadOtp) => bad_otp(cx),
            Err(NotKept::NoTitle) => cx.toast(cx.s.needs_title),
            Err(NotKept::Failed) => cx.toast(cx.s.store_bad),
        }
        self.settled
    }

    fn is_empty(&self, cx: &mut Cx<'_>) -> bool {
        pieces(self.kind, true).iter().all(|p| cx.sys.secret_draft(*p).is_none_or(|t| t.text().is_empty()))
    }
}

impl Screen for SecretEdit {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.new = arg & NEW != 0;
        self.id = if self.new { 0 } else { arg };
        self.kind = match arg & 7 {
            0 => SecretKind::Code,
            2 => SecretKind::Key,
            3 => SecretKind::Note,
            _ => SecretKind::Login,
        };
    }

    /// Only where to go on: the texts themselves are sealed in the entry.
    fn save(&self) -> Resume {
        Resume([self.id, (self.begun || self.again).into(), self.untitled.into(), 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.id, self.again, self.untitled) = (r.0[0], r.0[1] != 0, r.0[2] != 0);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let new = self.new;
        ui.title_back(if new { s.new_secrets[self.kind as usize] } else { s.edit });
        if !cx.sys.is_open(Lock::Vault) || self.settled {
            return if closed(ui, cx) { Nav::Go(Id::Pin, what::VAULT) } else { Nav::Stay };
        }
        if !self.begun {
            self.begin(cx);
        }
        let mut nav = Nav::Stay;
        for (i, (p, e)) in pieces(self.kind, new).iter().zip(&mut self.edits).enumerate() {
            let y = CONTENT.y + 6 + i as i32 * 32;
            ui.c.label(8, y + 9, 224, s.secret_fields[*p as usize], &SMALL_BOLD, Ink::Black);
            if i == 0 {
                ui.autofocus();
            }
            let Some(buf) = cx.sys.secret_draft(*p) else { continue };
            match p {
                Piece::Password => {
                    ui.secret_field(Rect::new(74, y, 126, 26), e, buf, "");
                    if ui.button(Rect::new(206, y, 26, 26), Button::only(&icons::REPEAT, s.new_password)) {
                        nav = Nav::Go(Id::Generate, 0);
                    }
                }
                Piece::Otp => _ = ui.secret_field(Rect::new(74, y, 158, 26), e, buf, s.otp_hint),
                Piece::Notes => {
                    let look = hand_ui::Page { font: &UI, title: &UI, lead: 15, ruled: true };
                    ui.secret_page(Rect::new(66, y, 174, BAR_TOP - y - 4), e, buf, &look);
                }
                _ => _ = ui.field(Rect::new(74, y, 158, 26), e, buf, ""),
            }
        }
        if self.kind == SecretKind::Key && new {
            ui.c.prose((8, CONTENT.y + 46), 224, 16, s.key_made_here, &UI, Ink::Black, 160);
        }
        let mut bar = ui.bar();
        if bar.left(Button::new(s.done).enter()) {
            if self.keep(cx, false) {
                return if new && self.kind == SecretKind::Key { Nav::Replace(Id::Secret, self.id) } else { Nav::Back };
            }
            return Nav::Stay;
        }
        if bar.right(s.cancel) {
            self.settled = true;
            cx.sys.drop_draft();
            return Nav::Back;
        }
        nav
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Reply(Reply::Done) && self.begun {
            let at = pieces(self.kind, self.new).iter().position(|p| *p == Piece::Password);
            if let (Some(e), Some(t)) = (at.and_then(|i| self.edits.get_mut(i)), cx.sys.secret_draft(Piece::Password)) {
                *e = Edit::at_end(t.text());
            }
        }
        Nav::Stay
    }

    /// Going back or home, or a lock, must not lose what was typed. An alarm
    /// comes back to this form later.
    fn leave(&mut self, cx: &mut Cx<'_>) {
        // A key is made by Done only; its name waits in the draft.
        if !self.begun || self.settled || (self.id == 0 && self.kind == SecretKind::Key) {
            return;
        }
        if self.id == 0 && self.is_empty(cx) {
            self.settled = true;
            return cx.sys.drop_draft();
        }
        let title = cx.s.no_title;
        if let Some(t) = cx.sys.secret_draft(Piece::Title).filter(|t| t.text().trim().is_empty()) {
            t.splice(0..t.text().len(), title);
            self.untitled = true;
        }
        self.keep(cx, true);
    }
}

/// Sheet: makes a password for the entry that is being edited.
#[derive(Default)]
pub struct Generate {
    recipe: Option<Recipe>,
    made: Str<108>,
}

impl Drop for Generate {
    fn drop(&mut self) {
        self.made.wipe();
    }
}

/// 20 letters and digits are taken nearly everywhere.
const USUAL: Recipe = Recipe { words: false, length: 20, capitals: true, digits: true, signs: false };

impl Generate {
    fn make(&mut self, cx: &mut Cx<'_>, r: Recipe) {
        self.recipe = Some(r);
        self.made.wipe();
        self.made = cx.sys.make_password(&r);
    }
}

impl Screen for Generate {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        self.make(cx, USUAL);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let mut r = self.recipe.unwrap_or(USUAL);
        let bits = cx.sys.strength(&r);
        let d = Dialog { head: s.new_password, room: 186, ..Dialog::default() };
        let buttons = [Button::new(s.cancel), Button::only(&icons::REPEAT, s.another), Button::new(s.use_it).enter()];
        let made = self.made;
        let used = ui.dialog(&d, &buttons, |ui, at| {
            let (x, w) = (at.x + 12, at.w - 24);
            ui.c.frame(Rect::new(x, at.y, w, 46), 1, Ink::Black);
            for (i, line) in TERM6.lines(&made, w - 12).take(3).enumerate() {
                ui.c.quiet_text(x + 6, at.y + 5 + 13 * i as i32, line, &TERM6, Ink::Black);
            }
            ui.c.tell_hidden(Rect::new(x + 6, at.y + 5, w - 12, 36), &made, true);
            let row = |i: i32| Rect::new(at.x + 3, at.y + 52 + 26 * i, at.w - 6, 26);
            if ui.row(row(0), &Row::new(s.words_word).toggle(r.words)).clicked {
                r.words = !r.words;
                r.length = if r.words { 5 } else { USUAL.length };
            }
            let (least, most) = if r.words { (3, 12) } else { (8, 64) };
            let mut length = i32::from(r.length) - least;
            ui.c.label(x, at.y + 86, 232 - x, &text!("{} {}", s.length_word, r.length) as &Str<24>, &UI, Ink::Black);
            if ui.slider(x + 80, at.y + 81, w - 80, &mut length, most - least) {
                r.length = (length + least) as u8;
            }
            if !r.words {
                for (i, on) in [&mut r.capitals, &mut r.digits, &mut r.signs].into_iter().enumerate() {
                    let place = Rect::new(x + i as i32 * 64, at.y + 110, 60, 24);
                    if ui.button(place, Button::new(s.classes[i]).on(*on)) {
                        *on = !*on;
                    }
                }
            }
            ui.c.label(x, at.y + 146, 232 - x, &text!("{bits} {}", s.bits_word) as &Str<24>, &SMALL_BOLD, Ink::Black);
            let worth = s.strengths[usize::from(bits >= 50) + usize::from(bits >= 66) + usize::from(bits >= 90)];
            ui.c.label(x, at.y + 162, w, worth, &SMALL, Ink::Black);
        });
        if self.recipe != Some(r) {
            self.make(cx, r);
        }
        match used {
            Some(0) => Nav::Back,
            Some(1) => {
                self.make(cx, r);
                Nav::Stay
            }
            Some(_) => {
                if let Some(t) = cx.sys.secret_draft(Piece::Password) {
                    t.splice(0..t.text().len(), &self.made);
                }
                Nav::Reply(Reply::Done)
            }
            None if ui.key(Key::Backspace) => Nav::Back,
            None => Nav::Stay,
        }
    }

    fn is_sheet(&self) -> bool {
        true
    }
}
