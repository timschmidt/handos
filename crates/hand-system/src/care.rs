//! What the owner asks of the card as a whole, and not of a file on it: to
//! keep the report of a crash there, and to let go of it.
//!
//! Letting go has three steps. [`Joined`](crate::Joined) ends what the services
//! have open: [`Care::is_closed`]. Then whoever has the file system ends
//! what others have open, writes out what is left and gives the card up, and
//! says so: `card_is_out`, or `card_stays`.

use crate::carry::trouble;
use crate::proof::write_all;
use hand_apps::Notice;
use hand_apps::services::{CardUse, Crash};
use hand_apps::strings::Strings;
use hand_fs::{BlockDevice, Error, OpenMode, Sector, Volume};
use hand_ui::{Str, text};

/// The folder of the reports. The owner is to find it, so it is not hidden.
pub const REPORTS: &str = "/HandOS";
/// More are not kept beside each other.
const MOST: u32 = 99;

/// So long the services have to end what they do, in milliseconds.
const PATIENCE: u64 = 30_000;

/// How far letting go has come.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Leaving {
    #[default]
    No,
    /// The services end what they do, since then.
    Ends(u64),
    /// They have ended it.
    Closed,
    /// A computer has it.
    Lent,
    /// It can be taken out.
    Out,
}

/// What for.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Goal {
    #[default]
    Eject,
    /// Everything on it goes, and it is empty then.
    Format,
    /// A computer gets it as a USB drive.
    Lend,
}

/// Why a card could not be formatted: the places in `Strings::format_failed`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotFormatted {
    /// It is divided in a way that we do not know. Nothing was written.
    Layout,
    /// It may only be read.
    Locked,
    /// It went away, or it is broken.
    Card,
}

impl<E> From<Error<E>> for NotFormatted {
    fn from(e: Error<E>) -> Self {
        match e {
            Error::Io(_) => Self::Card,
            _ => Self::Layout,
        }
    }
}

/// Makes the card empty. Nobody may have its file system. It takes some
/// seconds; if the card goes away meanwhile, there is no file system on it.
///
/// # Errors
/// Why not.
pub async fn format<D: BlockDevice>(card: &mut D, serial: u32, buf: &mut [Sector]) -> Result<(), NotFormatted> {
    hand_fs::format::format(card, None, serial, buf).await?;
    Ok(())
}

/// Why the card cannot go now: the places in `Strings::eject_held`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Held {
    Recording,
    Track,
    Copy,
    Computer,
    Update,
    /// Only for formatting: the keys were pressed by a computer.
    Typed,
    Backup,
    Export,
    Ferry,
}

/// A text for the card. It is made when it is written: both can be told at any
/// time, and memory is short.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Report {
    Crash,
    /// What the hardware test has found.
    Test,
}

/// The lines that the page of a crash shows as the report. The sentence above
/// them can tell what the owner did, so it stays there.
pub(crate) fn crash_text(crash: &Crash) -> Str<800> {
    let mut text = Str::new();
    for line in crash.lines.iter().filter(|l| !l.is_empty()) {
        text.push_str(line);
        text.push_str("\n");
    }
    text
}

/// See the [module's](self) description.
#[derive(Default)]
pub struct Care {
    has_card: bool,
    /// To be written.
    report: Option<Report>,
    /// It is on this card already.
    kept: bool,
    news: Option<Notice>,
    leaving: Leaving,
    goal: Goal,
    /// There is a card without a file system that we know. Whoever looks for
    /// the card says so, after [`Joined::set_card`](crate::Joined::set_card).
    pub is_unreadable: bool,
    /// A computer has pressed keys or the glass lately, by the console.
    pub is_typed: bool,
    /// A computer is sending a file. Whoever has the port says so.
    pub takes_a_file: bool,
}

impl Care {
    /// There is a card now, perhaps another one; or there is none.
    pub(crate) fn set_card(&mut self, there: bool) {
        (self.has_card, self.report, self.kept, self.leaving) = (there, None, false, Leaving::No);
        self.is_unreadable = false;
    }

    /// The services have ended what they did: nothing of theirs is open any
    /// more, and they begin nothing.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.leaving == Leaving::Closed
    }

    /// Whoever finds [`Care::is_closed`] formats the card, and does not let go
    /// of it.
    #[must_use]
    pub fn formats(&self) -> bool {
        self.goal == Goal::Format && matches!(self.leaving, Leaving::Ends(_) | Leaving::Closed)
    }

    /// The same, and a computer gets it.
    #[must_use]
    pub fn lends(&self) -> bool {
        self.goal == Goal::Lend && matches!(self.leaving, Leaving::Ends(_) | Leaving::Closed)
    }

    pub(crate) fn is_ending(&self) -> bool {
        matches!(self.leaving, Leaving::Ends(_))
    }

    /// None while nothing is asked of the card.
    pub(crate) fn state(&self) -> Option<CardUse> {
        match self.leaving {
            Leaving::No => self.is_unreadable.then_some(CardUse::Unreadable),
            _ if self.formats() => Some(CardUse::Formatting),
            Leaving::Ends(_) | Leaving::Closed => Some(CardUse::Closing),
            Leaving::Lent => Some(CardUse::Lent),
            Leaving::Out => Some(CardUse::Out),
        }
    }

    /// True if the services are to end what they do.
    pub(crate) fn leave(&mut self, goal: Goal, held: Option<Held>, ms: u64, words: &'static Strings) -> bool {
        let can = self.has_card || (goal != Goal::Eject && self.is_unreadable);
        if !can || self.leaving != Leaving::No {
            return false;
        }
        if let Some(why) = held {
            self.news = Some(Notice::Refused(words.eject_held[why as usize]));
            return false;
        }
        self.goal = goal;
        // Nothing can be open on one that cannot be read.
        self.leaving = if self.has_card { Leaving::Ends(ms) } else { Leaving::Closed };
        true
    }

    /// After each step in which they had something to do. True if they have
    /// taken too long.
    pub(crate) fn is_late(&self, ms: u64) -> bool {
        matches!(self.leaving, Leaving::Ends(since) if ms.saturating_sub(since) > PATIENCE)
    }

    pub(crate) fn closed(&mut self) {
        self.leaving = Leaving::Closed;
    }

    /// A computer has it now.
    pub(crate) fn lent(&mut self) {
        self.leaving = Leaving::Lent;
    }

    pub(crate) fn out(&mut self, words: &'static Strings) {
        (self.leaving, self.news) = (Leaving::Out, Some(Notice::Told(words.eject_done)));
    }

    pub(crate) fn formatted(&mut self, done: Result<(), NotFormatted>, words: &'static Strings) {
        self.news = Some(match done {
            Ok(()) => Notice::Told(words.format_done),
            Err(why) => Notice::Refused(words.format_failed[why as usize]),
        });
    }

    pub(crate) fn refuse(&mut self, why: &'static str) {
        self.tell(Notice::Refused(why));
    }

    pub(crate) fn tell(&mut self, news: Notice) {
        self.news = Some(news);
    }

    /// This is to go to the card, if there is one.
    pub(crate) fn save(&mut self, report: Report) {
        if self.has_card {
            self.report = Some(report);
        }
    }

    /// What waits for [`Care::write`].
    pub(crate) fn due(&self) -> Option<Report> {
        self.report
    }

    /// Once after something was done, or could not be.
    pub(crate) fn take_news(&mut self) -> Option<Notice> {
        self.news.take()
    }

    /// Writes what was waiting. There is news then.
    pub(crate) async fn write<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        words: &'static Strings,
        report: Report,
        text: &str,
    ) {
        self.report = None;
        // There is one crash, but a test can find something else each time.
        let done = match report {
            Report::Crash if self.kept => Ok(true),
            Report::Crash => write_report(card, "crash", text).await,
            Report::Test => write_report(card, "hardware", text).await,
        };
        if report == Report::Crash {
            self.kept = matches!(done, Ok(true));
        }
        self.news = Some(match done {
            Ok(true) => Notice::Told(words.report_saved),
            Ok(false) => Notice::Refused(words.too_many_reports),
            Err(e) => Notice::Refused(words.card_troubles[trouble(&e) as usize]),
        });
    }
}

/// A new file each time. False if there are too many already.
async fn write_report<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    name: &str,
    text: &str,
) -> Result<bool, Error<D::Error>> {
    match card.create_dir(REPORTS).await {
        Ok(()) | Err(Error::AlreadyExists) => {}
        Err(e) => return Err(e),
    }
    for n in 1..=MOST {
        let path: Str<32> = text!("{REPORTS}/{name}-{n:02}.txt");
        let mut file = match card.open(&path, OpenMode::CreateNew).await {
            Ok(f) => f,
            Err(Error::AlreadyExists) => continue,
            Err(e) => return Err(e),
        };
        let mut done = write_all(card, &mut file, text.as_bytes()).await;
        done = done.and(card.close(file).await);
        if done.is_ok() {
            done = card.flush().await;
        }
        if done.is_err() {
            // Half a report helps nobody.
            _ = card.remove(&path).await;
        }
        return done.map(|()| true);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hand_apps::strings::EN;
    use hand_fs::host::{FaultyDisk, SparseDisk, blank, block_on};
    use hand_fs::{CacheSlot, DirEntry, FsKind, MountOptions};

    fn crash() -> Crash {
        let lines = ["HandOS 0.1.0", "Rune took the processor down", "tile.rs:214", "", "", ""].map(Into::into);
        // What the page says above the report.
        Crash { saved: "Your track was saved up to 10:40.".into(), lines, ..Crash::default() }
    }

    fn cards() -> [SparseDisk; 2] {
        [blank(FsKind::ExFat, 8, 64 << 11), blank(FsKind::Fat32, 1, 64 << 11)]
    }

    fn names(card: &mut Volume<'_, impl BlockDevice>) -> Vec<String> {
        let (mut all, mut e) = (Vec::new(), DirEntry::new());
        let Ok(mut at) = block_on(card.open_dir(REPORTS)) else { return all };
        while block_on(card.read_dir(&mut at, &mut e)).unwrap_or(false) {
            all.push(e.name().to_owned());
        }
        all
    }

    fn put(care: &mut Care, card: &mut Volume<'_, impl BlockDevice>, report: Report, text: &str) -> Option<Notice> {
        care.save(report);
        assert_eq!(care.due(), Some(report));
        block_on(care.write(card, &EN, report, text));
        assert_eq!(care.due(), None);
        care.take_news()
    }

    fn ask(care: &mut Care, card: &mut Volume<'_, impl BlockDevice>) -> Option<Notice> {
        put(care, card, Report::Crash, &crash_text(&crash()))
    }

    #[test]
    fn a_report_holds_its_lines_and_nothing_else() {
        for disk in cards() {
            let mut cache = [CacheSlot::EMPTY; 8];
            let mut card = block_on(Volume::mount(disk, &mut cache, MountOptions::default())).unwrap();
            let mut care = Care::default();
            // Without a card nothing waits for the next one.
            care.save(Report::Crash);
            assert_eq!(care.due(), None);
            for _ in 0..2 {
                // The second time it is there already.
                care.set_card(true);
                assert_eq!(ask(&mut care, &mut card), Some(Notice::Told(EN.report_saved)));
                assert_eq!(ask(&mut care, &mut card), Some(Notice::Told(EN.report_saved)));
            }
            assert_eq!(names(&mut card), ["crash-01.txt", "crash-02.txt"]);
            let mut f = block_on(card.open("/HandOS/crash-02.txt", OpenMode::Read)).unwrap();
            let mut b = [0; 400];
            let n = block_on(card.read_exact_or_eof(&mut f, &mut b)).unwrap();
            assert_eq!(&b[..n], b"HandOS 0.1.0\nRune took the processor down\ntile.rs:214\n");
        }
    }

    /// A test can find something else each time, and a crash in between is
    /// another matter.
    #[test]
    fn each_test_has_a_file_of_its_own() {
        let [disk, _] = cards();
        let mut cache = [CacheSlot::EMPTY; 8];
        let mut card = block_on(Volume::mount(disk, &mut cache, MountOptions::default())).unwrap();
        let mut care = Care::default();
        care.set_card(true);
        for text in ["Keys: Passed\n", "Keys: Failed\n"] {
            assert_eq!(put(&mut care, &mut card, Report::Test, text), Some(Notice::Told(EN.report_saved)));
            assert_eq!(ask(&mut care, &mut card), Some(Notice::Told(EN.report_saved)));
        }
        assert_eq!(names(&mut card), ["hardware-01.txt", "crash-01.txt", "hardware-02.txt"]);
        let mut f = block_on(card.open("/HandOS/hardware-02.txt", OpenMode::Read)).unwrap();
        let mut b = [0; 40];
        let n = block_on(card.read_exact_or_eof(&mut f, &mut b)).unwrap();
        assert_eq!(&b[..n], b"Keys: Failed\n");
    }

    #[test]
    fn a_full_folder_is_told_and_nothing_is_replaced() {
        let mut cache = [CacheSlot::EMPTY; 8];
        let [disk, _] = cards();
        let mut card = block_on(Volume::mount(disk, &mut cache, MountOptions::default())).unwrap();
        block_on(card.create_dir(REPORTS)).unwrap();
        for n in 1..=MOST {
            let f = block_on(card.open(&format!("{REPORTS}/crash-{n:02}.txt"), OpenMode::CreateNew)).unwrap();
            block_on(card.close(f)).unwrap();
        }
        let mut care = Care::default();
        care.set_card(true);
        assert_eq!(ask(&mut care, &mut card), Some(Notice::Refused(EN.too_many_reports)));
        assert_eq!(names(&mut card).len(), MOST as usize);
    }

    /// The card is pulled at any write: that it is saved is only said if it is.
    #[test]
    fn a_card_that_goes_away_is_told() {
        for disk in cards() {
            for cut in 0.. {
                let mut cache = [CacheSlot::EMPTY; 8];
                let faulty = FaultyDisk::new(disk.clone(), Some(cut));
                let mut card = block_on(Volume::mount(faulty, &mut cache, MountOptions::default())).unwrap();
                let mut care = Care::default();
                care.set_card(true);
                let news = ask(&mut care, &mut card);
                let left = card.into_device();
                let is_cut = left.is_cut();
                let mut card = block_on(Volume::mount(left.inner, &mut cache, MountOptions::default())).unwrap();
                if news == Some(Notice::Told(EN.report_saved)) {
                    let f = block_on(card.open("/HandOS/crash-01.txt", OpenMode::Read)).unwrap();
                    assert_eq!(f.size(), 54);
                    if !is_cut {
                        break;
                    }
                } else {
                    assert!(matches!(news, Some(Notice::Refused(_))), "{news:?}");
                }
            }
        }
    }
}
