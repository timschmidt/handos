//! `r27`: what an app asks of the owner on a sheet of HandOS's own: a file or
//! a folder of the card, where to save one, a recording, a message. The app
//! sees only what comes of it, and nothing of the sheet.

use super::computers::Late;
use super::messages::writable;
use super::parts::choose;
use crate::screen::{Cx, Message, Nav, Screen};
use crate::services::{AppAsk, Chat, FolderState, Give};
use crate::strings::size;
use hand_ui::font::{SMALL, SMALL_BOLD, UI_BOLD};
use hand_ui::tokens::layout::ROW_COMPACT;
use hand_ui::{Button, Dialog, Edit, Ink, Key, ListEvent, ListState, Press, Rect, Row, Str, Ui, draw_row, icons, text};

/// Sheet: see [`Programs::app_ask`](crate::services::Programs::app_ask).
/// Argument: the program.
#[derive(Default)]
pub struct AppAsks {
    id: u32,
    late: Late,
    list: ListState,
    /// The folder that the list belongs to.
    seen: u32,
    name: Str<40>,
    edit: Edit,
    /// Who gets the message.
    chat: Option<u32>,
}

/// What somebody may press without meaning it: the sheet has just come.
const FIRST_MOMENT: u64 = 400;

impl AppAsks {
    fn head(&self, cx: &Cx<'_>, a: &AppAsk) -> Str<64> {
        let i = match a {
            AppAsk::File => 0,
            AppAsk::Folder => 1,
            AppAsk::Save(_) => 2,
            AppAsk::Sound(_) => 3,
            AppAsk::Message(_) => 4,
        };
        text!("{} {}", cx.sys.program_by(self.id).unwrap_or_default().name, cx.s.app_asks[i])
    }

    /// The folder that is open, in `r`. True when a file was chosen.
    fn folder(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, r: Rect) -> bool {
        let s = cx.s;
        let (folder, row) = cx.sys.folder_opened();
        if folder != self.seen {
            (self.seen, self.list) = (folder, ListState::at(row));
        }
        let path = cx.sys.folder();
        let up = !path.is_empty();
        let head = Rect::new(r.x, r.y - 6, r.w, 22);
        if up {
            ui.c.image(r.x + 8, r.y - 4, &icons::BACK, Ink::Black);
        }
        let name = path.rsplit('/').next().filter(|_| up).unwrap_or(s.card);
        ui.c.label(r.x + if up { 28 } else { 12 }, r.y, r.w - 40, name, &SMALL_BOLD, Ink::Black);
        // Back leads to the folder above first.
        if ui.touched(head).clicked || up && ui.key(Key::Backspace) {
            cx.sys.leave_folder();
        }
        ui.c.hline(r.x + 2, r.y + 16, r.w - 4);
        let (count, area) = (cx.sys.files(), Rect::new(r.x + 2, r.y + 17, r.w - 4, r.h - 17));
        if count == 0 {
            let why = match cx.sys.folder_state() {
                FolderState::Ready => s.empty_folder,
                FolderState::Reading => s.reading_folder,
                FolderState::NoCard => s.no_card,
                FolderState::Failed => s.card_bad,
            };
            ui.c.label_centre(r.x + r.w / 2, area.y + 30, r.w - 24, why, &UI_BOLD, Ink::Black);
            return false;
        }
        let event = ui.autofocus().list(area, ROW_COMPACT, count, &mut self.list, |c, r, i, on| {
            let Some(f) = cx.sys.file(i) else { return };
            let bytes = size(f.bytes);
            let row = Row::new(&f.name).icon(if f.folder { &icons::FOLDER } else { &icons::FILE }).last();
            draw_row(c, r, &if f.folder { row.chevron() } else { row.value(&bytes) }, on);
        });
        matches!(event, Some(ListEvent::Open(_))) && self.enter(cx)
    }

    /// Opens the folder in the line that is marked. False if it is one.
    fn enter(&mut self, cx: &mut Cx<'_>) -> bool {
        let i = self.list.sel();
        if cx.sys.file(i).is_some_and(|f| f.folder) {
            cx.sys.enter_folder(i);
            return false;
        }
        cx.sys.file(i).is_some()
    }

    fn message_sheet(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, d: Dialog<'_>) -> Nav {
        let s = cx.s;
        let chat = self.chat.and_then(|c| cx.sys.chat(c));
        // What is sent cannot be taken back: Enter alone makes a new line.
        let mut send = matches!(ui.press(), Some(Press { key: Key::Enter, shift: true, .. }));
        if send {
            ui.take();
        }
        let own = self.chat.and_then(|c| cx.sys.draft(c)).is_some_and(|d| !d.text().trim().is_empty());
        let (limit, mut len) = (self.chat.map_or(0, |c| cx.sys.limit(c)), 0);
        let mut pick = false;
        let mut button = Button::new(s.send);
        if chat.is_none() {
            button = button.disabled(s.nobody_to_send);
        }
        let d = Dialog { room: 152, ..d };
        let used = ui.dialog(&d, &[Button::new(s.cancel), button], |ui, r| {
            ui.c.label(r.x + 12, r.y - 2, 30, s.to_whom, &SMALL_BOLD, Ink::Black);
            let who = chat.as_ref().map_or(s.choose.into(), full_name);
            pick = ui.wide_popup(r.x + 44, r.y - 4, r.w - 56, &who);
            if let Some(t) = cx.sys.ask_text() {
                ui.autofocus().tall_field(
                    Rect::new(r.x + 12, r.bottom() - 46, r.w - 24, 26),
                    6,
                    &mut self.edit,
                    t,
                    s.message_hint,
                );
                len = t.text().len();
            }
            let note: Str<80> = match () {
                () if own => s.own_draft.into(),
                () if len > limit && chat.is_some() => text!("−{} {}", len - limit, s.left),
                () => Str::new(),
            };
            ui.c.prose((r.x + 12, r.bottom() - 14), r.w - 24, 11, &note, &SMALL, Ink::Black, r.bottom() + 8);
        });
        send |= used == Some(1);
        if pick {
            let mut names = [Str::<48>::new(); 6];
            let n = names.iter_mut().zip(writable(cx)).map(|(to, c)| *to = full_name(&c)).count();
            if n == 0 {
                cx.toast(s.nobody_to_send);
            } else {
                choose(cx, 0, &names[..n], None);
            }
        }
        if used == Some(0) || ui.key(Key::Backspace) {
            return Nav::Back;
        }
        match () {
            () if !send || len == 0 => {}
            () if chat.is_none() => cx.toast(s.nobody_to_send),
            () if own => cx.toast(s.own_draft),
            () if len > limit => cx.toast(s.too_long),
            () => {
                cx.sys.give(Give::Message(self.chat.unwrap_or_default()));
                if cx.sys.app_ask().is_some() && !cx.sys.knows_time() {
                    cx.toast(s.needs_clock);
                }
            }
        }
        Nav::Stay
    }

    fn sound_sheet(ui: &mut Ui<'_>, cx: &mut Cx<'_>, d: Dialog<'_>, most: u32) {
        let s = cx.s;
        let now = cx.sys.recording();
        let d = Dialog { body: s.records_why, room: 84, ..d };
        let used = ui.dialog(&d, &[Button::new(s.stop).icon(&icons::STOP).enter()], |ui, r| {
            let Some(now) = &now else { return };
            let time = |n: u32| -> Str<8> { text!("{}:{:02}", n / 60, n % 60) };
            let far: Str<32> = text!("{} {} {}", time(now.seconds), s.of_word, time(most));
            ui.c.label_centre(r.x + r.w / 2, r.y + 8, r.w - 24, &far, &UI_BOLD, Ink::Black);
            for (i, h) in now.levels.iter().enumerate() {
                let h = i32::from(*h).min(50);
                ui.c.fill(Rect::new(r.x + 24 + i as i32 * 3, r.y + 52 - h / 2, 2, h), Ink::Black);
            }
            ui.c.dots(r.x + 24, r.y + 52, 168, Ink::Black);
        });
        ui.wake_at(ui.now + 200);
        if used.is_some() || ui.key(Key::Backspace) {
            cx.sys.give(Give::Sound);
        }
    }
}

/// Two people can have one name: then a part of the key is behind it.
fn full_name(c: &Chat) -> Str<48> {
    match c.key_end() {
        Some(key) => text!("{} {key}", c.name),
        None => c.name.as_str().into(),
    }
}

/// Whether two names differ in nothing but large and small letters.
fn is_same(a: &str, b: &str) -> bool {
    a.trim().chars().flat_map(char::to_lowercase).eq(b.trim().chars().flat_map(char::to_lowercase))
}

impl Screen for AppAsks {
    fn open(&mut self, cx: &mut Cx<'_>, id: u32) {
        (self.id, self.late) = (id, Late::after(cx.now + FIRST_MOMENT));
        match cx.sys.app_ask().map(|a| a.1) {
            Some(AppAsk::Message(to)) => {
                // Two of one name: the owner says which.
                let mut all = writable(cx).filter(|c| is_same(&c.name, &to));
                let first = all.next();
                let alone = all.next().is_none();
                drop(all);
                self.chat = first.filter(|_| alone).map(|c| c.id);
                self.edit = cx.sys.ask_text().map_or(Edit::default(), |t| Edit::at_end(t.text()));
            }
            Some(AppAsk::Sound(_)) | None => {}
            Some(a) => {
                if let AppAsk::Save(name) = a {
                    self.name = name;
                    self.edit = Edit::at(name.rfind('.').filter(|n| *n > 0).unwrap_or(name.len()));
                }
                cx.sys.use_card(true);
            }
        }
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        self.late.hold_back(ui);
        let s = cx.s;
        let Some((_, a)) = cx.sys.app_ask() else { return Nav::Back };
        let head = self.head(cx, &a);
        let d = Dialog { head: &head, ..Dialog::default() };
        // By its name: another one may be marked in the list.
        let this: Str<32> = match cx.sys.folder().rsplit('/').next().unwrap_or("") {
            "" => text!("{} {}", s.use_word, s.card),
            name if name.chars().count() <= 12 => text!("{} {name}", s.use_word),
            _ => s.use_folder.into(),
        };
        let (d, last, give) = match a {
            AppAsk::Message(_) => return self.message_sheet(ui, cx, d),
            AppAsk::Sound(most) => {
                Self::sound_sheet(ui, cx, d, most);
                return Nav::Stay;
            }
            AppAsk::File => (Dialog { room: 186, ..d }, Button::new(s.open), Give::File(0)),
            AppAsk::Folder => (Dialog { room: 186, ..d }, Button::new(&this), Give::Folder),
            AppAsk::Save(_) => (Dialog { room: 170, ..d }, Button::new(s.save_here).enter(), Give::SaveAs("")),
        };
        let no_card = cx.sys.folder_state() == FolderState::NoCard;
        let last = match () {
            () if no_card => last.disabled(s.no_card),
            () if give == Give::File(0) && cx.sys.files() == 0 => last.disabled(s.empty_folder),
            () if give == Give::SaveAs("") && self.name.trim().is_empty() => last.disabled(s.no_name),
            () => last,
        };
        let mut chosen = false;
        let cancel = if no_card { Button::new(s.cancel).enter() } else { Button::new(s.cancel) };
        let used = ui.dialog(&d, &[cancel, last], |ui, mut r| {
            if give == Give::SaveAs("") {
                let field = Rect::new(r.x + 12, r.y - 4, r.w - 24, 26);
                ui.autofocus().field(field, &mut self.edit, &mut self.name, s.name);
                (r.y, r.h) = (r.y + 32, r.h - 32);
            }
            chosen = self.folder(ui, cx, r);
        });
        if used == Some(0) || ui.key(Key::Backspace) {
            return Nav::Back;
        }
        let pressed = used == Some(1);
        match give {
            Give::File(_) if chosen || pressed && self.enter(cx) => cx.sys.give(Give::File(self.list.sel())),
            Give::Folder if pressed => cx.sys.give(give),
            Give::SaveAs(_) if pressed => cx.sys.give(Give::SaveAs(self.name.trim())),
            _ => {}
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if let Message::Chosen(i) = m {
            let c = writable(cx).nth(i.into());
            self.chat = c.map(|c| c.id).or(self.chat);
        }
        Nav::Stay
    }

    fn is_sheet(&self) -> bool {
        true
    }
}
