//! What a running program asks of the owner on a sheet: a file or a folder of
//! the card, where to save one, a recording, a message.
//!
//! The program is a stranger here. It never learns a path; what it wants is
//! done only after the owner has pressed something on a sheet that the shell
//! draws; and there is one sheet at a time. Whatever takes the sheet away, be
//! it the lock, a call or another screen, cancels what it asked for, and ends
//! a recording: its name is the answer then.
//!
//! Texts on their way lie in the buffer of the program's state, which is
//! stored before and goes straight to flash meanwhile.

use super::hand::{Hand, Wish};
use super::shelf::{Part, What};
use super::{Desk, Side};
use crate::bare::Rest;
use crate::carry::trouble;
use crate::folder::{HIDDEN, Path, below, find};
use crate::joined::Joined;
use crate::proof::write_all;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{AppAsk, Files as _, Give, Messages as _, Player as _, Recorder as _, Trouble};
use hand_apps::{Id, Notice};
use hand_fs::{BlockDevice, DirEntry, Error, OpenMode, Volume};
use hand_rune_abi::host::{Answer, Session};
use hand_ui::{Str, TextBuf, text};

/// The longest text that a file can have here.
const TEXT: usize = 32 << 10;
const _: () = assert!(TEXT <= super::FILE_MAX);
/// The longest message that a program can write.
const LETTER: usize = 4 << 10;
/// The longest recording, in seconds.
/// Names of a folder that a program gets, and entries that are looked at.
const NAMES: usize = 200;
const LOOKS: usize = 1000;
/// Files of one name beside each other.
const SAME: u32 = 99;

/// The first byte of a record that only points to a recording. No value and no
/// sound of a program begins with it.
const POINTS: u8 = 0xFF;

const ONE_AT_A_TIME: &str = "HandOS does one of these at a time";
const NO_FILE: &str = "There is no such file in the folder";

/// A name of the card as the program knows it. Longer ones are left out.
type Name = Str<120>;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Stage {
    /// The shell has not opened the sheet yet.
    Coming,
    Shown,
}

/// A question on the sheet.
#[derive(Clone, Copy)]
struct Ask {
    number: u32,
    what: AppAsk,
    stage: Stage,
}

/// What the card is to do for it.
#[derive(Clone, Copy)]
enum Errand {
    /// The file with this place in [`Asks::path`].
    Open {
        index: u32,
        name: Str<64>,
    },
    List,
    Save(Str<40>),
    /// For this request, out of the folder that was chosen.
    Read(u32, Name),
}

/// An answer that waits until the program can take it. Its text is in the
/// buffer.
#[derive(Clone, Copy)]
enum Ready {
    Cancelled,
    Done,
    Refused(&'static str),
    File(Name),
    Folder(Name),
    Text,
    Recorded(Str<40>),
}

/// A recording for a program. It goes on until the tape has ended, also if the
/// program has not waited for that.
#[derive(Clone, Copy)]
struct Tape {
    /// 0: nobody waits any more.
    number: u32,
    program: u32,
    most: u32,
    stops: bool,
    /// How it was when something was last heard of it.
    file: Str<40>,
    seconds: u32,
}

#[derive(Default)]
pub(super) struct Asks {
    ask: Option<Ask>,
    errand: Option<Errand>,
    ready: Option<(u32, Ready)>,
    tape: Option<Tape>,
    /// The folder of the errand.
    path: Path,
    /// The one out of which the program may read.
    chosen: Option<Path>,
    /// The buffer of the state holds `len` bytes of ours.
    pub lent: bool,
    len: usize,
    /// A recording that the program wants to be played.
    listen: Option<Str<40>>,
}

impl Asks {
    /// Nothing waits for an answer.
    pub fn is_idle(&self) -> bool {
        self.ask.is_none() && self.errand.is_none() && self.ready.is_none() && self.tape.is_none()
    }

    /// The program has ended.
    pub fn end(&mut self) {
        (self.ask, self.errand, self.ready, self.chosen, self.listen) = (None, None, None, None, None);
        self.lent = false;
        if let Some(t) = &mut self.tape {
            t.number = 0;
        }
    }

    /// There is another card, or none.
    pub fn set_card(&mut self, gone: &'static str) {
        self.chosen = None;
        if let Some(Errand::Read(number, _)) = self.errand.take() {
            self.ready = Some((number, Ready::Refused(gone)));
        }
    }

    /// The question has its answer.
    fn settle(&mut self, r: Ready) {
        if let Some(a) = self.ask.take() {
            (self.ready, self.errand) = (Some((a.number, r)), None);
        }
    }

    /// The owner has gone from the sheet. A recording ends with what it has.
    fn cancel(&mut self) {
        if self.tape.is_some() {
            self.ask = None;
        } else {
            let sound = self.ask.is_some_and(|a| matches!(a.what, AppAsk::Sound(_)));
            self.settle(if sound { Ready::Refused("Nothing was recorded") } else { Ready::Cancelled });
        }
    }
}

impl Side {
    /// Brings an answer to the program as soon as there is room for it.
    pub(super) fn answer_ask(&mut self, session: &mut Session<'_>) {
        let Some((number, ready)) = &self.asks.ready else { return };
        let text = || self.state.get(..self.asks.len).and_then(|b| str::from_utf8(b).ok()).unwrap_or("");
        let answer = match ready {
            Ready::Cancelled => Answer::Cancelled,
            Ready::Done => Answer::Done,
            Ready::Refused(why) => Answer::Failed(why),
            Ready::File(name) => Answer::File { name, text: text() },
            Ready::Folder(name) => Answer::Folder { name, files: text() },
            Ready::Text => Answer::Text(text()),
            Ready::Recorded(name) => Answer::Text(name),
        };
        if session.answer(*number, answer) {
            (self.asks.ready, self.asks.lent) = (None, false);
        }
    }
}

/// A name for a new file, with an ending. Nothing if nothing is left of it.
fn clean(name: &str) -> Option<Str<40>> {
    let mut to = Str::<40>::new();
    let name = name.trim().trim_matches('.');
    let (stem, end) = name.rsplit_once('.').filter(|n| n.1.len() <= 8).unwrap_or((name, "txt"));
    let fit = |c: char| if c.is_control() || "\"*/:<>?\\|".contains(c) { '-' } else { c };
    let stem = stem.trim_matches([' ', '.']);
    let end = if end.is_empty() { "txt" } else { end };
    for c in stem.get(..stem.floor_char_boundary(28))?.trim_end().chars() {
        to.push(fit(c));
    }
    if to.is_empty() {
        return None;
    }
    to.push('.');
    end.chars().for_each(|c| to.push(fit(c)));
    Some(to)
}

impl<F: NorFlash, R: Rest> Hand<'_, '_, F, R> {
    /// Takes up a question for the owner. The wish is what there is to say at
    /// once.
    pub(super) fn ask(&mut self, number: u32, what: AppAsk, text: &str) -> Option<Wish> {
        if !self.side.asks.is_idle() {
            return Some(Wish::Refused(ONE_AT_A_TIME));
        }
        let most = if matches!(what, AppAsk::Message(_)) { LETTER } else { TEXT };
        if text.len() > most {
            return Some(Wish::Refused(if most == TEXT { "A file can have 32 KB" } else { "A message can have 4 KB" }));
        }
        let what = match what {
            AppAsk::Save(name) => AppAsk::Save(clean(&name).unwrap_or_else(|| "text.txt".into())),
            AppAsk::Sound(_) if self.shelf.get(self.id).is_none() => {
                return Some(Wish::Refused("Only an app can do this"));
            }
            AppAsk::Sound(_) if !self.shelf.has_room(self.id, "", 5) => {
                return Some(Wish::Refused("The folder of this app is full"));
            }
            w => w,
        };
        if matches!(what, AppAsk::Save(_) | AppAsk::Message(_)) {
            if !self.side.save_state(self.shelf, self.around.organiser, self.ms) {
                return Some(Wish::Refused("The device has no room left for this"));
            }
            let plain = matches!(what, AppAsk::Save(_));
            let side = &mut *self.side;
            let mut len = 0;
            // What the owner would not see is not sent for them.
            for c in text.chars().map(|c| if plain || c == '\n' || !c.is_control() { c } else { ' ' }) {
                let Some(to) = side.state.get_mut(len..len + c.len_utf8()) else { break };
                c.encode_utf8(to);
                len += c.len_utf8();
            }
            (side.state_of, side.state_len, side.asks.lent, side.asks.len) = (0, 0, true, len);
        }
        self.side.asks.ask = Some(Ask { number, what, stage: Stage::Coming });
        self.side.told = true;
        None
    }

    /// Reads a file of the folder that the owner has chosen.
    pub(super) fn read_chosen(&mut self, number: u32, name: &str) -> Option<Wish> {
        let asks = &mut self.side.asks;
        if asks.chosen.is_none() {
            return Some(Wish::Refused("No folder is chosen"));
        }
        if !asks.is_idle() {
            return Some(Wish::Refused(ONE_AT_A_TIME));
        }
        if name.is_empty() || name.len() > 120 || name.starts_with('.') || name.contains(['/', '\\']) {
            return Some(Wish::Refused(NO_FILE));
        }
        asks.errand = Some(Errand::Read(number, name.into()));
        None
    }

    /// Plays `name` if it is a recording. `None`: it is a sound like others.
    pub(super) fn play_recording(&mut self, name: &str, sound: bool) -> Option<Result<(), &'static str>> {
        let part = self.shelf.file(self.reads, name)?;
        let is = super::Shelf::read(self.around.organiser, part, |b| b.first() == Some(&POINTS));
        if is != Some(true) {
            return None;
        }
        if sound {
            self.side.asks.listen = Some(name.into());
            self.side.told = true;
        }
        Some(Ok(()))
    }
}

/// The message in the buffer, for the field on the sheet.
impl TextBuf for Side {
    fn text(&self) -> &str {
        self.state.get(..self.asks.len).and_then(|b| str::from_utf8(b).ok()).unwrap_or("")
    }
    fn splice(&mut self, range: core::ops::Range<usize>, with: &str) -> bool {
        let Some(to) = self.state.get_mut(..LETTER) else { return false };
        hand_ui::string::splice(to, &mut self.asks.len, range, with)
    }
}

/// Reads a whole text. Its length, without the mark that some programs put in
/// front.
async fn read_text<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    e: &DirEntry,
    to: &mut [u8],
    s: &'static hand_apps::strings::Strings,
) -> Result<usize, &'static str> {
    let why = |e: Error<D::Error>| s.card_troubles[trouble(&e) as usize];
    if e.is_dir() {
        return Err(NO_FILE);
    }
    let to = to.get_mut(..TEXT).ok_or(s.large_text)?;
    if e.size() > TEXT as u64 {
        return Err(s.large_text);
    }
    let mut file = card.open_entry(e).map_err(why)?;
    let len = card.read_exact_or_eof(&mut file, to).await.map_err(why)?;
    let text = to.get(..len).unwrap_or(&[]);
    if text.contains(&0) || str::from_utf8(text).is_err() {
        return Err(s.no_text_file);
    }
    let mark = if text.starts_with("\u{feff}".as_bytes()) { 3 } else { 0 };
    to.copy_within(mark..len, 0);
    Ok(len - mark)
}

/// The names of the files in `folder`, one to a line; the length of that.
async fn list<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    folder: &str,
    e: &mut DirEntry,
    to: &mut [u8],
) -> Result<usize, Error<D::Error>> {
    let mut at = card.open_dir(if folder.is_empty() { "/" } else { folder }).await?;
    let (mut len, mut count) = (0, 0);
    for _ in 0..LOOKS {
        match card.read_dir_step(&mut at, e).await {
            Ok(true) => {}
            Err(Error::Again) => continue,
            Ok(false) => break,
            Err(e) => return Err(e),
        }
        let name = e.name();
        if e.is_dir() || e.attributes() & HIDDEN != 0 || name.starts_with('.') || name.len() > 120 {
            continue;
        }
        let Some(room) = to.get_mut(len..=len + name.len()).filter(|_| count < NAMES) else { break };
        room.iter_mut().zip(name.bytes().chain([b'\n'])).for_each(|(to, b)| *to = b);
        (len, count) = (len + name.len() + 1, count + 1);
    }
    Ok(len)
}

/// A new file each time: what is there stays.
async fn save<D: BlockDevice>(card: &mut Volume<'_, D>, folder: &str, name: &str, bytes: &[u8]) -> Result<(), Trouble> {
    let (stem, end) = name.rsplit_once('.').unwrap_or((name, "txt"));
    for n in 1..=SAME {
        let name: Str<48> = if n == 1 { name.into() } else { text!("{stem} {n}.{end}") };
        let path = below(folder, &name).ok_or(Trouble::TooLong)?;
        let mut file = match card.open(&path, OpenMode::CreateNew).await {
            Ok(f) => f,
            Err(Error::AlreadyExists) => continue,
            Err(e) => return Err(trouble(&e)),
        };
        let mut done = write_all(card, &mut file, bytes).await;
        done = done.and(card.close(file).await);
        if done.is_ok() {
            done = card.flush().await;
        }
        if done.is_err() {
            // Half of it helps nobody.
            _ = card.remove(&path).await;
        }
        return done.map_err(|e| trouble(&e));
    }
    Err(Trouble::Taken)
}

impl Desk {
    /// The buffer is free for a text, or has one already.
    fn lend_buffer<F: NorFlash>(&mut self, org: &mut crate::organiser::Organiser<'_, F>) -> bool {
        if self.side.asks.lent {
            return true;
        }
        let free = self.save_state(org);
        if free {
            (self.side.state_of, self.side.state_len, self.side.asks.lent, self.side.asks.len) = (0, 0, true, 0);
        }
        free
    }
}

impl<F: NorFlash, R: Rest> Joined<'_, F, R> {
    /// What the card has to do for a program that runs. True if there was
    /// something.
    pub(super) async fn ask_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let Some(errand) = self.rune.side.asks.errand else { return false };
        let s = self.words;
        if !self.rune.lend_buffer(&mut self.organiser) {
            self.end_errand(Err(s.no_room_for_it));
            return true;
        }
        let Self { rune, folder, .. } = self;
        let Side { state, asks, .. } = &mut rune.side;
        let why = |e: Trouble| s.card_troubles[e as usize];
        let e = folder.scratch();
        let done = match errand {
            Errand::Open { index, name } => match find(card, &asks.path, index, &name, e).await {
                Ok(()) => read_text(card, e, state, s).await.map(|len| {
                    asks.len = len;
                    Ready::File(e.name().into())
                }),
                Err(e) => Err(why(trouble(&e))),
            },
            Errand::List => match list(card, &asks.path, e, state).await {
                Ok(len) => {
                    (asks.len, asks.chosen) = (len, Some(asks.path));
                    let name = asks.path.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(s.card);
                    Ok(Ready::Folder(name.into()))
                }
                Err(e) => Err(why(trouble(&e))),
            },
            Errand::Save(name) => {
                let text = state.get(..asks.len).unwrap_or(&[]);
                save(card, &asks.path, &name, text).await.map(|()| Ready::Done).map_err(why)
            }
            Errand::Read(_, name) => {
                let path = asks.chosen.as_ref().and_then(|c| below(c, &name));
                let there = match &path {
                    Some(p) => card.stat(p, e).await.map_err(|e| trouble(&e)),
                    None => Err(Trouble::Gone),
                };
                match there {
                    Ok(()) if e.attributes() & HIDDEN != 0 => Err(NO_FILE),
                    Ok(()) => read_text(card, e, state, s).await.map(|len| {
                        asks.len = len;
                        Ready::Text
                    }),
                    Err(Trouble::Gone) => Err(NO_FILE),
                    Err(e) => Err(why(e)),
                }
            }
        };
        if matches!(errand, Errand::Save(_)) && done.is_ok() {
            self.folder.look_again();
            self.lists_changed();
        }
        self.end_errand(done);
        true
    }

    /// What does not work on a sheet is for the owner, who can choose again.
    /// Only a program that reads by itself has to know.
    fn end_errand(&mut self, done: Result<Ready, &'static str>) {
        let asks = &mut self.rune.side.asks;
        match (asks.errand.take(), done) {
            (Some(Errand::Read(number, _)), done) => {
                asks.ready = Some((number, done.unwrap_or_else(Ready::Refused)));
            }
            (_, Ok(r)) => asks.settle(r),
            (_, Err(why)) => self.care.tell(Notice::Refused(why)),
        }
        self.rune.side.told = true;
    }

    pub(super) fn current_ask(&self) -> Option<(u32, AppAsk)> {
        self.rune.side.asks.ask.map(|a| (a.number, a.what))
    }

    pub(super) fn message_text(&mut self) -> Option<&mut dyn TextBuf> {
        match self.current_ask()?.1 {
            AppAsk::Message(_) => Some(&mut self.rune.side),
            _ => None,
        }
    }

    pub(super) fn give_to_ask(&mut self, give: Give<'_>) {
        // What is on its way comes first.
        let Some(ask) = self.rune.side.asks.ask.filter(|_| self.rune.side.asks.errand.is_none()) else { return };
        let errand = match (ask.what, give) {
            (AppAsk::File, Give::File(i)) => {
                let row = self.folder.file(i).filter(|r| !r.folder);
                row.zip(self.folder.place(i)).map(|(r, p)| Errand::Open { index: p.1, name: r.name })
            }
            (AppAsk::Folder, Give::Folder) => Some(Errand::List),
            (AppAsk::Save(_), Give::SaveAs(name)) => clean(name).map(Errand::Save),
            (AppAsk::Sound(_), Give::Sound) => {
                self.rune.side.asks.cancel();
                return self.tape_step();
            }
            (AppAsk::Message(_), Give::Message(chat)) => {
                if self.send_for_ask(chat) {
                    self.rune.side.asks.settle(Ready::Done);
                    self.pump();
                }
                return;
            }
            _ => return,
        };
        if let (Some(path), Some(errand)) = (self.folder.shown_path(), errand) {
            (self.rune.side.asks.path, self.rune.side.asks.errand) = (*path, Some(errand));
        }
    }

    /// Sends the text on the sheet to `chat`, as if the owner had typed it
    /// there. False if that did not work; then nothing is left of it there.
    fn send_for_ask(&mut self, chat: u32) -> bool {
        let limit = self.limit(chat);
        let text = self.rune.side.text();
        if !self.can_write(chat) || text.trim().is_empty() || text.len() > limit {
            return false;
        }
        // What they have begun to write there is theirs.
        let Some(draft) = self.talk.draft(chat).filter(|d| d.text().trim().is_empty()) else { return false };
        if !draft.splice(0..draft.text().len(), text) {
            return false;
        }
        self.mail.send(&mut self.talk, chat);
        let Some(draft) = self.talk.draft(chat) else { return true };
        let sent = draft.text().is_empty();
        if !sent {
            draft.splice(0..draft.text().len(), "");
        }
        sent
    }

    pub(super) fn watch_ask(&mut self, top: Option<Id>, sheet: Option<Id>) {
        let asks = &mut self.rune.side.asks;
        let Some(ask) = &mut asks.ask else { return };
        let there = top.is_some() && sheet == Some(Id::AppAsks);
        match ask.stage {
            _ if there => ask.stage = Stage::Shown,
            Stage::Coming if matches!(top, Some(Id::RuneApp | Id::Output)) => return,
            _ => asks.cancel(),
        }
        self.tape_step();
        self.pump();
    }

    /// Begins the recording of a program once its sheet is there, and ends it.
    pub(crate) fn tape_step(&mut self) {
        let program = self.rune.running().0;
        let asks = &mut self.rune.side.asks;
        if let Some(name) = asks.listen.take() {
            self.music.play_path(&text!("{}/{name}", hand_recorder::name::FOLDER) as &Str<96>, true);
        }
        let Some(tape) = &mut asks.tape else {
            let Some(Ask { number, what: AppAsk::Sound(most), stage }) = asks.ask else { return };
            if !self.folder.has_card() {
                asks.settle(Ready::Refused("There is no card"));
            } else if self.dictaphone.is_busy() {
                asks.settle(Ready::Refused("Something is being recorded already"));
            } else if stage == Stage::Shown {
                asks.tape = Some(Tape { number, program, most, stops: false, file: Str::new(), seconds: 0 });
                // It would be heard in the recording, which also takes its memory.
                if self.music.track().is_some_and(|t| !t.paused) {
                    self.music.pause();
                }
                self.dictaphone.set_choice(1);
                self.dictaphone.record();
            }
            return;
        };
        if let Some(now) = self.dictaphone.recording() {
            (tape.file, tape.seconds) = (now.file.as_str().into(), now.seconds);
            if !tape.stops && (asks.ask.is_none() || now.seconds >= tape.most) {
                tape.stops = true;
                self.dictaphone.stop_recording();
            }
            return;
        }
        let Tape { number, program, file, seconds, .. } = *tape;
        (asks.tape, asks.ask) = (None, None);
        let kept = !file.is_empty() && seconds > 0 && self.note_recording(program, &file, seconds);
        let asks = &mut self.rune.side.asks;
        if number != 0 {
            let r = if kept { Ready::Recorded(file) } else { Ready::Refused("Nothing was recorded") };
            asks.ready = Some((number, r));
        }
        self.rune.side.told = true;
    }

    /// The card has failed, or is gone with what was recorded.
    pub(crate) fn lose_tape(&mut self) {
        if let Some(t) = &mut self.rune.side.asks.tape {
            t.file = Str::new();
        }
    }

    /// The program knows the recording by its name from now on.
    fn note_recording(&mut self, program: u32, file: &str, seconds: u32) -> bool {
        let Self { rune, organiser, .. } = self;
        if rune.shelf.get(program).is_none() || rune.side.cleared || !rune.shelf.has_room(program, file, 5) {
            return false;
        }
        let part = Part { len: 5, at: organiser.utc(), name: file.into(), ..Part::new(What::File, program) };
        let [a, b, c, d] = seconds.to_le_bytes();
        rune.shelf.put(organiser, &part, |w| _ = w.raw(&[POINTS, a, b, c, d])).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_cannot_lead_a_file_elsewhere() {
        for (name, is) in [
            ("trees.csv", "trees.csv"),
            ("../../Books/a.epub", "-..-Books-a.epub"),
            ("a", "a.txt"),
            ("  .hidden", "hidden.txt"),
            ("a\nb?.md", "a-b-.md"),
            ("öööööööööööööööööööööö.csv", "öööööööööööööö.csv"),
        ] {
            assert_eq!(clean(name).as_deref(), Some(is), "{name}");
        }
        assert_eq!((clean(""), clean(" .. "), clean("...")), (None, None, None));
    }
}
