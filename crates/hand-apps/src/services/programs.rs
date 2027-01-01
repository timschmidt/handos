//! Programs in Rune: their projects, the editor's desk, and the one that runs.

use super::{Day, Moment};
pub use crate::bench::Report;
pub use crate::workshop::Workshop;
pub use hand_reference::Reference;
pub use hand_rune_abi::calls::Permission;
pub use hand_rune_abi::host::{Services, Session};
pub use hand_rune_abi::package::Icon;
pub use hand_rune_abi::view::{AppView, MapPainter};
use hand_ui::{Str, TextBuf};

/// How a project stands, as its list says in words.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Standing {
    /// From a template, or received, and never run.
    #[default]
    New,
    /// Changed since its last run.
    Changed,
    /// The last run found an error in this line, from 1.
    Wrong(u32),
    Runs,
}

/// A program with what the lists need to know.
#[derive(Clone, Copy, Debug, Default)]
pub struct Program {
    /// Never 0, and the same as long as the program exists.
    pub id: u32,
    pub name: Str<24>,
    pub lines: u32,
    pub changed: Moment,
    pub standing: Standing,
    /// It has no page and only prints.
    pub script: bool,
    pub in_launcher: bool,
    /// An index into `Strings::categories`.
    pub category: u8,
    /// None is the tile with the diamond.
    pub icon: Option<Icon>,
    /// It came from someone else and was not accepted as one's own.
    pub foreign: bool,
    /// The number on its icon in the launcher; 0 for none.
    pub badge: u16,
}

/// Something that a program may ask for, and the owner's answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Access {
    pub what: Permission,
    /// The host, for the network.
    pub host: Str<48>,
    /// `None`: it did not ask yet.
    pub allowed: Option<bool>,
    pub used: Option<Day>,
}

impl Access {
    /// The network, before the app has named a host. There is nothing to
    /// allow yet: that is asked host by host.
    #[must_use]
    pub fn is_any_host(&self) -> bool {
        self.what == Permission::Http && self.host.is_empty()
    }
}

/// What a program takes up.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Takes {
    /// Of the memory while it runs, in KB, and the most that it may use.
    pub memory: u32,
    pub limit: u32,
    /// Bytes that it saved.
    pub saved: u32,
}

/// An app that somebody sent.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Parcel {
    pub id: u32,
    /// Whom it says it is from, and how it came: "by mesh".
    pub from: Str<32>,
    pub way: Str<16>,
    pub at: Moment,
    /// How long its text is.
    pub bytes: u32,
    /// It came from a file: nobody knows whose it is, and it is gone as soon
    /// as the owner leaves its page.
    pub file: bool,
    /// The program whose place it takes if it is kept.
    pub former: Option<Former>,
}

/// Where a program came from that was not written here.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Came {
    /// Empty if nobody is known: "from the card" is all there is then.
    pub from: Str<32>,
    pub way: Str<16>,
    pub at: Moment,
    /// Its text was changed on this device.
    pub changed: bool,
    /// When the owner took it as their own.
    pub taken: Option<Moment>,
}

/// A file that the owner has opened, on its way to become a [`Parcel`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Arriving {
    #[default]
    Nothing,
    Reading,
    /// It was not taken; a sentence says why.
    Refused(&'static str),
}

/// An older edition of an app that arrived.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Former {
    pub id: u32,
    /// Both are certainly from the same author. If not, the owner decides, and
    /// is asked for every permission again.
    pub proven: bool,
}

/// What the running program wants of the owner, on a sheet that is HandOS's
/// own: the program sees only what comes of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppAsk {
    File,
    Folder,
    /// A name for it, which the owner can change.
    Save(Str<40>),
    /// It records, for so many seconds at most.
    Sound(u32),
    /// For whom; the text is [`Programs::ask_text`].
    Message(Str<32>),
}

/// What the owner does on that sheet. To leave it is to cancel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Give<'a> {
    /// File `i` of the folder that [`Files`](crate::services::Files) shows.
    File(usize),
    /// The folder that is shown.
    Folder,
    /// Into the folder that is shown, under this name.
    SaveAs(&'a str),
    /// What was recorded.
    Sound,
    /// The message goes to this conversation.
    Message(u32),
}

/// What the last start came to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RunState {
    #[default]
    Nothing,
    /// The compiler works, or the first page is not there yet.
    Starting,
    /// It has worked for so long before its first page that the owner is asked.
    Slow,
    Open,
    /// It did not start: the errors are in the report.
    Refused,
    /// It ended by itself, or was closed.
    Ended,
    /// An error ended it: see [`Report::failure`].
    Failed,
}

/// What [`Programs::stage`] lends.
pub type Play<'a> = &'a mut dyn FnMut(&mut Session<'static>, &mut AppView, &mut dyn Services, &mut dyn MapPainter);

/// The programs. Without the memory for a desk (see [`crate::bench`]) all
/// that edits and runs does nothing.
pub trait Programs {
    /// The projects, the one that was changed last first.
    fn programs(&self) -> usize;
    fn program(&self, i: usize) -> Option<Program>;
    fn program_by(&self, id: u32) -> Option<Program>;
    /// What its first page is called in the source, if that is plain to see.
    fn title_of(&mut self, id: u32) -> Option<Str<24>>;
    /// `None` when there is no room for another one.
    fn create_program(&mut self, name: &str, source: &str) -> Option<u32>;
    fn duplicate_program(&mut self, id: u32) -> Option<u32>;
    /// Makes one of `hand_samples::SAMPLES` an app of the owner's, in the
    /// launcher. `None` without room for it, or while a book needs the memory.
    fn take_sample(&mut self, i: usize) -> Option<u32>;
    fn trash_program(&mut self, id: u32);
    /// Out of the trash. False if there is no room for one more.
    fn restore_program(&mut self, id: u32) -> bool;
    /// Name, picture and category as the launcher shows them.
    fn dress_program(&mut self, id: u32, name: &str, icon: Option<Icon>, category: u8);
    fn set_in_launcher(&mut self, id: u32, on: bool);
    /// The owner has read it and takes it as their own.
    fn adopt_program(&mut self, id: u32);
    /// `None` for one that was written here, or came before this was noted.
    fn came(&self, id: u32) -> Option<Came>;

    /// Saved versions, the latest first: when, and how many lines.
    fn version_of(&self, id: u32, i: usize) -> Option<(Moment, u32)>;
    /// The present text becomes a version of its own.
    fn restore_version(&mut self, id: u32, i: usize);
    /// What it can ask for.
    fn access(&self, id: u32, i: usize) -> Option<Access>;
    fn set_access(&mut self, id: u32, i: usize, on: bool);
    fn needs(&self, id: u32) -> Takes;
    /// The app that arrived last and was not decided on.
    fn parcel(&self) -> Option<Parcel>;
    /// Keeps it, or throws it away. A newer edition takes the place of the
    /// older one, with its data. False if there is no room.
    fn keep_parcel(&mut self, keep: bool) -> bool;
    /// Reads file `i` of the folder that [`Files`](crate::services::Files)
    /// shows as an app. False if there is no card for it.
    fn open_app_file(&mut self, i: usize) -> bool;
    fn arriving(&self) -> Arriving;
    /// Writes an app of the owner's to the card, without its data. A notice
    /// says when it is done. False if there is no card, or it is busy.
    fn save_app_file(&mut self, id: u32) -> bool;
    /// Deletes all that an app has saved or set to ring. The app stays, with
    /// its versions and permissions; if it runs, it ends.
    fn clear_data(&mut self, id: u32);

    /// Opens a program in the editor. Nothing happens to one that is open
    /// already. False if there is none, or no desk.
    fn edit_program(&mut self, id: u32) -> bool;
    /// Pages about Rune and HandOS. Empty if the device has none.
    fn reference(&self) -> Reference<'static>;
    /// Lends the editor. `f` is not called without a desk.
    fn workshop(&mut self, f: &mut dyn FnMut(&mut Workshop<'static>));

    /// Starts a program: the text as it is in the editor, or the last version
    /// that ran, as the launcher does. What ran before ends. False if it
    /// cannot be started now.
    fn run_program(&mut self, id: u32, edited: bool) -> bool;
    fn close_program(&mut self);
    /// Another screen lies over the running program, or no longer. A covered
    /// one may be closed for the `wake` of another; its state is kept.
    fn cover_program(&mut self, covered: bool);
    /// The program that was started last, and what came of it.
    fn progress(&self) -> (u32, RunState);
    /// Lends the running program, with what answers it and what draws maps.
    fn stage(&mut self, f: Play<'_>);
    /// What the program printed, and what Rune found wrong.
    fn report(&self) -> Option<&Report>;
    fn clear_output(&mut self);
    /// Works out one line with the state of the program; line and answer go
    /// to the report. False if this cannot be done now.
    fn work_out(&mut self, id: u32, line: &str) -> bool;

    /// A program from someone else runs, or still ends. Until then nobody may
    /// be asked for the PIN: what is on the screen could be the program's.
    fn stranger_runs(&self) -> bool;
    /// What is on the clipboard now, for programs that may read it; `None`
    /// for a password.
    fn share_clip(&mut self, text: Option<&str>);
    /// Calls `f` with what a program has copied, or with `None` if the
    /// clipboard has to be wiped. Not at all if there is nothing new.
    fn clip_news(&mut self, f: &mut dyn FnMut(Option<&str>));
    /// The next message that a program has for the owner: the program and the
    /// text. It is shown once nothing else lies over the screen.
    fn banner_news(&mut self) -> Option<(u32, Str<64>)>;
    /// True once after a program has set an alarm.
    fn alarm_news(&mut self) -> bool {
        false
    }
    /// The screen and its argument that the running program wants to open.
    fn way_news(&mut self) -> Option<(crate::Id, u32)>;

    /// What the running program waits for, until it has its answer, and the
    /// number of this question.
    fn app_ask(&self) -> Option<(u32, AppAsk)>;
    /// The message that it has written, for the owner to change.
    fn ask_text(&mut self) -> Option<&mut dyn TextBuf>;
    /// A notice tells when it did not work; otherwise the question is gone.
    fn give(&mut self, what: Give<'_>);
    /// The shell tells after each event what the owner sees: the screen, and
    /// the sheet over it. Nothing is recorded but under its sheet, and a
    /// question that nobody sees any more is cancelled.
    fn show_ask(&mut self, top: Option<crate::Id>, sheet: Option<crate::Id>);
}
