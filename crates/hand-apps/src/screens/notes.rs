//! `26-notes` and `27-note-edit`.
//!
//! A recording belongs to a note by a line in its text that names its file:
//! "[REC-20261231-140500.flac]". So it goes wherever the text goes, to a
//! computer and back too, and can be written, moved and deleted like the rest.
use super::Id;
use super::categories;
use super::launcher::LookUp;
use super::parts::{Finder, FinderEvent, find_after};
use super::pin::what;
use super::recorder;
use crate::screen::{Cx, Gone, Message, Nav, Question, Resume, Screen};
use crate::services::{Feature, Lock, LockStyle, Record};
use core::ops::Range;
use hand_ui::font::{UI, UI_BOLD};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    Button, CONTENT, Edit, ListEvent, ListState, Menu, Page, Row, Str, TEXT_ROOM, TextBuf, Ui, draw_row, icons, text,
};

/// Commands of both screens.
mod command {
    pub const NEW: u16 = 0;
    pub const DUPLICATE: u16 = 1;
    pub const DELETE: u16 = 2;
    pub const FIND: u16 = 3;
    pub const SEND: u16 = 4;
    pub const COPY: u16 = 5;
    pub const CATEGORY: u16 = 6;
    pub const PRIVATE: u16 = 7;
    pub const SHOW: u16 = 8;
    pub const VOICE: u16 = 9;
    pub const PLAY: u16 = 10;
}

/// The question whether to set a PIN first. No note has this number, and the
/// one above it is the shell's own question.
const NO_LOCK: u32 = u32::MAX - 1;
/// Whether to record although the note is private.
const ALOUD: u32 = u32::MAX - 2;
/// The note has to have room for so many bytes before a recording begins.
const VOICE_ROOM: usize = 96;

/// Answers of the two lists of categories start here.
const FILTER: u16 = 32;
const CATEGORY: u16 = 64;

fn menu(cx: &Cx<'_>, m: &mut Menu, open: bool) {
    let s = cx.s;
    m.item(s.new_note, 'N', command::NEW)
        .item(s.duplicate, 'D', command::DUPLICATE)
        .item(s.delete_note, 'T', command::DELETE)
        .group();
    if open {
        m.item(s.find_in_note, 'F', command::FIND);
    }
    if cx.planned() {
        m.item(s.send_by_mesh, 'S', command::SEND);
    }
    m.item(s.copy_all, 'C', command::COPY).group().item(s.category, 'K', command::CATEGORY);
    if !open {
        m.item(s.show_category, 'L', command::SHOW);
    }
    m.item(s.private, 'P', command::PRIVATE);
}

/// Does what the commands say to the note `id`.
fn act(cx: &mut Cx<'_>, id: Option<u32>, title: &str, m: Message) -> Nav {
    let s = cx.s;
    match (m, id) {
        (Message::Command(command::NEW), _) => return Nav::Go(Id::NoteEdit, cx.sys.add_note()),
        // Neither can read it before.
        (Message::Command(command::DUPLICATE | command::COPY), Some(id)) if is_shut(cx, id) => {
            return Nav::Go(Id::Pin, what::NOTES);
        }
        (Message::Command(command::DUPLICATE), Some(id)) => {
            if let Some(copy) = cx.sys.copy_note(id) {
                return Nav::Go(Id::NoteEdit, copy);
            }
        }
        (Message::Command(command::DELETE), Some(id)) => {
            let [before, after] = s.delete_note_ask;
            let title: Str<40> = if is_shut(cx, id) { s.private_note } else { title }.into();
            cx.ask(Question {
                id,
                head: s.delete_note_head,
                body: text!("{before}{title}{after}"),
                icon: Some(&icons::ALERT),
                yes: s.delete,
            });
        }
        (Message::Confirmed(q), Some(id)) if q == id => {
            cx.sys.trash_note(id);
            cx.toast_undo(s.note_deleted, Gone::Record(Record::Note, q));
        }
        (Message::Command(command::COPY), Some(id)) => {
            let mut text: Str<TEXT_ROOM> = Str::new();
            if let Some(t) = cx.sys.note_text(id) {
                text.push_str(t.text());
            }
            cx.copy(&text);
        }
        (Message::Command(command::CATEGORY), Some(id)) => {
            categories::choose(cx, Record::Note, CATEGORY, s.none, cx.sys.category_of(Record::Note, id));
        }
        (Message::Chosen(c), Some(id)) if c >= CATEGORY => match categories::chosen(Record::Note, CATEGORY, c) {
            Ok(i) => cx.sys.set_note_category(id, i),
            Err(nav) => return nav,
        },
        (Message::Command(command::PRIVATE), Some(id)) => {
            let on = !cx.sys.note_head(id).is_some_and(|n| n.private);
            if on && cx.sys.lock_style() == LockStyle::Off {
                // It would only look as if it were kept from others.
                cx.ask(Question {
                    id: NO_LOCK,
                    head: s.no_lock_head,
                    body: s.no_lock_why.into(),
                    icon: Some(&icons::STATUS_LOCK),
                    yes: s.set_a_lock,
                });
            } else if cx.sys.set_private(id, on) {
                cx.toast(if on { s.now_private } else { s.no_longer_private });
            } else {
                return Nav::Go(Id::Pin, what::NOTES);
            }
        }
        (Message::Confirmed(NO_LOCK), _) => return Nav::Go(Id::LockSetup, 0),
        _ => {}
    }
    Nav::Stay
}

/// A private note that nobody has unlocked.
fn is_shut(cx: &Cx<'_>, id: u32) -> bool {
    !cx.sys.is_open(Lock::Notes) && cx.sys.note_head(id).is_some_and(|n| n.private)
}

#[derive(Default)]
pub struct Notes {
    list: ListState,
    look_up: LookUp,
}

impl Screen for Notes {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, today) = (cx.s, cx.sys.now().moment().day);
        ui.title(s.notes);
        let mut nav = Nav::Stay;
        let count = cx.sys.notes();
        if count == 0 {
            ui.empty(&icons::APP_NOTES, s.no_notes, s.no_notes_why, None);
        }
        let event = ui.autofocus().list(CONTENT, ROW, count, &mut self.list, |c, r, i, sel| {
            let Some(n) = cx.sys.note(i) else { return };
            let (title, preview) = match () {
                () if n.title.is_empty() && n.private => (s.private_note, s.unlock_to_read),
                () if n.title.is_empty() => (s.empty_note, &*n.preview),
                () => (&*n.title, &*n.preview),
            };
            let mark = n.private.then_some(&icons::STATUS_LOCK);
            draw_row(c, r, &Row::new(title).second(preview).corner(&cx.when(today, n.changed)).mark(mark).bold(), sel);
        });
        match event {
            Some(ListEvent::Open(i)) => match cx.sys.note(i) {
                Some(n) if n.private && !cx.sys.is_open(Lock::Notes) => nav = Nav::Go(Id::Pin, what::NOTES),
                Some(n) => nav = Nav::Go(Id::NoteEdit, n.id),
                None => {}
            },
            // The row's own menu is the app's: it acts on the row in focus.
            Some(ListEvent::Hold(_)) | None => {}
        }
        if let Some(c) = ui.typed() {
            let title = |i| cx.sys.note(i).map_or(Str::<48>::new(), |n| n.title);
            if let Some(i) = self.look_up.letter(c, ui.now, count, title) {
                self.list.select(i);
            }
        }
        let mut bar = ui.bar();
        if bar.left(s.new) {
            nav = Nav::Go(Id::NoteEdit, cx.sys.add_note());
        }
        let shown = cx.sys.shown_category(Record::Note);
        if bar.pop(&categories::name(cx, Record::Note, shown, s.all)) {
            categories::choose(cx, Record::Note, FILTER, s.all, shown);
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        menu(cx, m, false);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if let Message::Chosen(c @ FILTER..CATEGORY) = m {
            match categories::chosen(Record::Note, FILTER, c) {
                Ok(i) => cx.sys.show_category(Record::Note, i),
                Err(nav) => return nav,
            }
            self.list = ListState::new();
            return Nav::Stay;
        }
        if m == Message::Command(command::SHOW) {
            categories::choose(cx, Record::Note, FILTER, cx.s.all, cx.sys.shown_category(Record::Note));
            return Nav::Stay;
        }
        let n = cx.sys.note(self.list.sel());
        act(cx, n.map(|n| n.id), n.as_ref().map_or("", |n| &n.title), m)
    }

    fn save(&self) -> Resume {
        let (sel, top) = self.list.save();
        Resume([sel, top, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = ListState::restore((r.0[0], r.0[1]));
    }
}

/// One note. What is typed is stored at once; there is nothing to save.
#[derive(Default)]
pub struct NoteEdit {
    id: u32,
    edit: Edit,
    finder: Option<Finder>,
    /// The recording that runs is to get its line, once its file has a name.
    awaits: bool,
    voice: Voice,
}

/// What the note has to do with recordings at the moment.
#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Voice {
    #[default]
    None,
    /// The caret stands in the line of one.
    Here,
    /// The one that runs is in this note.
    Runs,
}

/// The line of `text` in which the byte `at` is.
fn line_at(text: &str, at: usize) -> Range<usize> {
    let at = text.floor_char_boundary(at);
    let from = text[..at].rfind('\n').map_or(0, |i| i + 1);
    from..text[at..].find('\n').map_or(text.len(), |i| at + i)
}

/// The file that a line names, if it is the line of a recording.
fn file_in(line: &str) -> Option<&str> {
    let file = line.trim().strip_prefix('[')?.strip_suffix(']')?;
    let (stem, kind) = file.rsplit_once('.')?;
    let sounds = ["flac", "wav"].iter().any(|k| kind.eq_ignore_ascii_case(k));
    (sounds && !stem.is_empty() && !file.contains(['/', '\\', '[', ']'])).then_some(file)
}

/// Whether so much would still fit.
fn has_room(t: &mut dyn TextBuf) -> bool {
    let end = t.text().len();
    let fits = t.splice(end..end, core::str::from_utf8(&[b' '; VOICE_ROOM]).unwrap_or(""));
    fits && t.splice(end..end + VOICE_ROOM, "")
}

static LOOK: Page = Page { font: &UI, title: &UI_BOLD, lead: 21, ruled: true };

impl NoteEdit {
    fn title(&self, cx: &mut Cx<'_>) -> Str<48> {
        let t = cx.sys.note_text(self.id).map_or(Str::new(), |t| t.text().lines().next().unwrap_or("").into());
        if t.is_empty() { cx.s.empty_note.into() } else { t }
    }
}

/// Recordings in the note.
impl NoteEdit {
    fn record(&mut self, cx: &mut Cx<'_>) {
        if !cx.sys.note_text(self.id).is_some_and(has_room) {
            return cx.toast(cx.s.text_full);
        }
        self.awaits = recorder::record(cx);
    }

    /// The button and the command: begins, stops, or takes in what was begun
    /// elsewhere.
    fn press_voice(&mut self, cx: &mut Cx<'_>) {
        let s = cx.s;
        match (self.voice, cx.sys.recording()) {
            (Voice::Runs, _) => cx.sys.stop_recording(),
            (_, Some(_)) => self.awaits = true,
            // It would be easy to take it for as private as the note.
            _ if cx.sys.note_head(self.id).is_some_and(|n| n.private) => cx.ask(Question {
                id: ALOUD,
                head: s.voice_private_head,
                body: s.voice_private_why.into(),
                icon: Some(&icons::ALERT),
                yes: s.record,
            }),
            _ => self.record(cx),
        }
    }

    fn play(&self, cx: &mut Cx<'_>) -> Nav {
        let caret = self.edit.caret();
        let file = |t: &str| file_in(&t[line_at(t, caret)]).map(Str::<64>::from);
        match cx.sys.note_text(self.id).and_then(|t| file(t.text())) {
            Some(f) => recorder::play(cx, |cx| cx.sys.play_recording(&f)),
            None => Nav::Stay,
        }
    }

    /// Writes the line of the recording that runs, below that of the caret, and
    /// sees what the buttons are for.
    fn look_for_voice(&mut self, cx: &mut Cx<'_>) {
        let (s, running) = (cx.s, cx.sys.recording());
        let file = running.map(|r| r.file).filter(|f| !f.is_empty());
        self.awaits &= running.is_some();
        let now = cx.sys.now().moment();
        let when: Str<32> =
            if cx.sys.knows_time() { text!(" {} {}", s.day_month(now.day), cx.clock(now.minute)) } else { Str::new() };
        // None while a private note is shut: it waits until that is over.
        let Some(t) = cx.sys.note_text(self.id) else { return };
        if let Some(f) = file.filter(|_| core::mem::take(&mut self.awaits))
            && !t.text().contains(f.as_str())
        {
            let line = line_at(t.text(), self.edit.caret());
            let (empty, blank) = (t.text().trim().is_empty(), t.text()[line.clone()].trim().is_empty());
            let words: Str<VOICE_ROOM> = match () {
                () if empty => text!("{}{when}\n[{f}]\n", s.voice_note),
                () if blank => text!("[{f}]\n"),
                () => text!("\n[{f}]\n"),
            };
            self.edit.set(line.end, false);
            if !self.edit.insert(t, &words) {
                cx.toast(s.text_full);
                return;
            }
        }
        let Some(t) = cx.sys.note_text(self.id) else { return };
        let text = t.text();
        self.voice = match file {
            Some(f) if text.contains(f.as_str()) => Voice::Runs,
            _ if file_in(&text[line_at(text, self.edit.caret())]).is_some() => Voice::Here,
            _ => Voice::None,
        };
    }
}

impl NoteEdit {
    fn find(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let Some(f) = &mut self.finder else { return };
        match f.view(ui, cx.s) {
            Some(FinderEvent::Next) => {
                let text = cx.sys.note_text(self.id);
                // What is found is selected, and the next one is behind it.
                let from = self.edit.selection().end;
                match text.and_then(|t| find_after(t.text(), &f.what, from)) {
                    Some(r) => {
                        self.edit.set(r.start, false);
                        self.edit.set(r.end, true);
                    }
                    None => cx.toast(cx.s.nothing_found),
                }
            }
            Some(FinderEvent::Close) => {
                self.finder = None;
                ui.refocus();
            }
            None => {}
        }
    }
}

impl Screen for NoteEdit {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.id = arg;
        self.edit = cx.sys.note_text(arg).map_or(Edit::default(), |t| Edit::at_end(t.text()));
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        self.look_for_voice(cx);
        let title = self.title(cx);
        ui.title_back(&title);
        if self.finder.is_none() {
            ui.autofocus();
        }
        if let Some(t) = cx.sys.note_text(self.id) {
            ui.page(CONTENT, &mut self.edit, t, &LOOK);
        }
        if self.finder.is_some() {
            self.find(ui, cx);
            return Nav::Stay;
        }
        let category = cx.sys.category_of(Record::Note, self.id);
        let mut bar = ui.bar();
        if bar.left(cx.s.done) {
            return Nav::Back;
        }
        let find = bar.left(Button::only(&icons::FIND, cx.s.find));
        // While there is something to hear or to stop, that is more urgent than
        // the category, which the menu has too.
        let voice = match self.voice {
            Voice::None => {
                if bar.pop(&categories::name(cx, Record::Note, category, cx.s.none)) {
                    categories::choose(cx, Record::Note, CATEGORY, cx.s.none, category);
                }
                false
            }
            Voice::Here => bar.right(Button::new(cx.s.play).icon(&icons::PLAY)),
            Voice::Runs => bar.right(Button::new(cx.s.stop).icon(&icons::STOP)),
        };
        if voice && self.voice == Voice::Here {
            return self.play(cx);
        } else if voice {
            self.press_voice(cx);
        }
        if find {
            self.finder = Some(Finder::default());
            ui.refocus();
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        menu(cx, m, true);
        if self.voice == Voice::Here {
            m.group().item(cx.s.play_recording, 'L', command::PLAY);
        }
        if cx.sys.built(Feature::App(Id::Recorder)) {
            if self.voice != Voice::Here {
                m.group();
            }
            match self.voice {
                Voice::Runs => m.item(cx.s.stop_recording, 'R', command::VOICE),
                _ if cx.sys.recording().is_some() => m.item(cx.s.add_recording, 'R', command::VOICE),
                _ => m.item(cx.s.record_voice, 'R', command::VOICE),
            };
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Command(command::FIND) {
            self.finder = Some(Finder::default());
            return Nav::Stay;
        }
        match m {
            Message::Command(command::VOICE) => {
                self.press_voice(cx);
                return Nav::Stay;
            }
            Message::Command(command::PLAY) => return self.play(cx),
            Message::Confirmed(ALOUD) => {
                self.record(cx);
                return Nav::Stay;
            }
            _ => {}
        }
        let title = self.title(cx);
        let nav = act(cx, Some(self.id), &title, m);
        // The list, not a deleted note, is what comes next; Undo works there.
        if m == Message::Confirmed(self.id) { Nav::Back } else { nav }
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        // The switcher shows it, also after the notes are closed.
        if cx.sys.note_head(self.id).is_some_and(|n| n.private) {
            return Str::new();
        }
        self.title(cx).as_str().into()
    }

    fn save(&self) -> Resume {
        Resume([self.edit.caret() as u32, self.awaits.into(), 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.edit, self.awaits) = (Edit::at(r.0[0] as usize), r.0[1] != 0);
    }
}
