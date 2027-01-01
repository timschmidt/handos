//! All services of the screens in one: the working ones of this crate, and a
//! system that has the rest.

use crate::Work;
use crate::backup;
use crate::bare::Rest;
use crate::care::{self, Care, Goal, Held, NotFormatted, Report};
use crate::clocks::Clocks as Bells;
use crate::dictaphone::{Dictaphone, Ended, Progress, params};
use crate::drain::{self, Drain};
use crate::fetch;
use crate::folder::Folder;
use crate::gallery::Gallery;
use crate::games::Saves;
use crate::inside::Tell;
use crate::keeper::{Keeper, strength};
use crate::kept::{self, Drawer, HostStore, Loss};
use crate::keyboards::{self, Keyboards};
use crate::lend::{self, Lend};
use crate::listing::NextList;
use crate::map::Map;
use crate::nets::{self, Nets};
use crate::organiser::Organiser;
use crate::png;
use crate::post;
use crate::reader::Reader;
use crate::remote::Remote;
use crate::rune::Desk;
use crate::ssh;
use crate::sync::Shared;
use crate::talk::{Mail, Talk, parse_address, parse_key};
use crate::updates::{self, Trust, Updates};
use crate::vpn::Vpn;
use crate::wall::Wall;
use crate::waste;
use core::cell::RefCell;
use core::fmt::{self, Write as _};
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, RawMutex};
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::Notice;
use hand_apps::services::*;
use hand_apps::strings::{Strings, size};
use hand_apps::zones;
use hand_fs::{BlockDevice, Volume};
use hand_map::draw::Look as MapLook;
use hand_pim::zone::{Zone, ZoneRule};
use hand_recorder::name::Stamp;
use hand_ui::font::Faces;
use hand_ui::{Canvas, Key, Str, TextBuf, text};
use hand_vault::Block;

/// The screens' half of the player. Its other halves are tasks of their own,
/// perhaps on the other core: see `hand_music`.
pub type Music<'m> = hand_music::Music<'m, CriticalSectionRawMutex>;

/// See the [module's](self) description. `rest` answers whatever no other
/// part does: on the device [`Bare`](crate::Bare), and in the simulator a
/// system with invented data.
pub struct Joined<'m, F: NorFlash, R> {
    pub organiser: Organiser<'m, F>,
    pub map: Map<'m>,
    pub console: Remote<'m>,
    pub talk: Talk<'m>,
    /// What keeps the messages of `talk`.
    pub mail: Mail<'m, F>,
    pub keeper: Keeper<'m, F>,
    pub kept: Kept<F>,
    pub(crate) nets: Nets<F>,
    pub(crate) vpn: Vpn,
    pub(crate) keyboards: Keyboards<F>,
    pub games: Saves<'m, F>,
    pub folder: Folder<'m>,
    pub reader: Reader<'m>,
    pub gallery: Gallery<'m>,
    pub(crate) wall: Wall<F>,
    pub dictaphone: Dictaphone<'m>,
    /// What those four read lists with. Nothing is listed before it has
    /// memory: [`NextList::set_slots`].
    pub next_list: NextList<'m>,
    pub music: Music<'m>,
    pub care: Care,
    pub lend: Lend,
    /// It installs nothing before whoever has the flash replaces it: only they
    /// know whether there is a key.
    pub updates: Updates,
    /// It makes none before whoever has the flash replaces it, too.
    pub backups: backup::Backups,
    pub(crate) exchange: crate::exchange::Exchange,
    pub rune: &'static mut Desk,
    /// The telephone, as far as the modem has told of it.
    #[cfg(feature = "cellular")]
    pub(crate) cell: crate::cell::Handset,
    pub rest: R,
    /// To change them: [`Device::set_words`](hand_apps::services::Device::set_words).
    pub words: &'static Strings,
    pub(crate) clocks: Bells,
    /// Milliseconds since the start.
    pub(crate) ms: u64,
    /// Of the present minute.
    second: u8,
    /// The time was known once since the start.
    dated: bool,
    /// What too many wrong tries have erased, until the owner knows.
    loss: Option<Loss>,
    testing: Option<Test>,
    card_failed: Option<bool>,
    turns: Turns,
    mail_problem: Option<hand_pim::store::Error>,
    /// The battery's last week, once there is a place to keep it.
    drain: Drain,
    /// Where its week is kept. Opened for each round of writing: open, a drawer
    /// takes as much memory as the week.
    drain_flash: Option<F>,
    mixed: RefCell<Mixed>,
    /// This contact is to be written to the card.
    pub(crate) contact_out: Option<u32>,
}

/// The settings and hosts in flash, and what is still to be written.
pub struct Kept<F: NorFlash> {
    settings: kept::Settings<F>,
    hosts: HostStore<F>,
    /// The settings may be others than in flash, since then (ms).
    settings_since: Option<u64>,
    hosts_since: Option<u64>,
    /// The settings are being written, step by step.
    saving: bool,
    /// The last writing failed.
    failed: bool,
}

impl<F: NorFlash> Kept<F> {
    /// Opens both stores. An erased partition becomes an empty one.
    ///
    /// # Errors
    /// Those of the flash.
    pub fn mount(settings: F, hosts: F) -> Result<Self, kept::Error<F>> {
        let (settings, hosts) = (kept::Settings::mount(settings)?, HostStore::mount(hosts)?);
        Ok(Self { settings, hosts, settings_since: None, hosts_since: None, saving: false, failed: false })
    }
}

/// Who works on the card, in the order of their turns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum User {
    /// Lists folders, and does what the owner asked for in one.
    Folder,
    Reader,
    Gallery,
    Recordings,
    Walks,
    Copy,
    /// Files on their way from and to a host.
    Ferry,
    /// The shell of the device.
    Inside,
    /// Counts what is in the trash.
    Count,
}

const USERS: [User; 9] = [
    User::Folder,
    User::Reader,
    User::Gallery,
    User::Recordings,
    User::Walks,
    User::Copy,
    User::Ferry,
    User::Inside,
    User::Count,
];

/// Whose turn it is. A long job of one of them, such as a book of 10 MB, holds
/// up nobody else: a track is written every ten seconds.
#[derive(Clone, Copy, Debug, Default)]
struct Turns {
    /// The first of [`USERS`] to be asked.
    next: usize,
    /// The one that the owner looks at. It has every second turn.
    front: Option<User>,
    /// It had the last one.
    was_front: bool,
}

/// Where the battery's last week lies in its store.
const DRAIN: u16 = 1;

/// A slider or a name being typed is written once, when it rests.
const REST_MS: u64 = 1500;

impl<'m, F: NorFlash, R: Rest> Joined<'m, F, R> {
    /// Puts the parts together. [`Joined::load`] comes next.
    #[allow(clippy::too_many_arguments, reason = "each is a part of its own")]
    pub fn new(
        organiser: Organiser<'m, F>,
        map: Map<'m>,
        console: Remote<'m>,
        talk: Talk<'m>,
        mail: Mail<'m, F>,
        keeper: Keeper<'m, F>,
        kept: Kept<F>,
        games: Saves<'m, F>,
        folder: Folder<'m>,
        reader: Reader<'m>,
        gallery: Gallery<'m>,
        dictaphone: Dictaphone<'m>,
        music: Music<'m>,
        rune: &'static mut Desk,
        rest: R,
        words: &'static Strings,
    ) -> Self {
        let mut console = console;
        console.set_inside(words);
        Self {
            organiser,
            map,
            console,
            talk,
            mail,
            keeper,
            kept,
            nets: Nets::new(),
            vpn: Vpn::default(),
            keyboards: Keyboards::new(),
            games,
            folder,
            reader,
            gallery,
            wall: Wall::new(),
            dictaphone,
            next_list: NextList::new(),
            music,
            care: Care::default(),
            lend: Lend::default(),
            updates: Updates::new(Trust::NONE),
            backups: backup::Backups::new(None, false),
            exchange: crate::exchange::Exchange::default(),
            rune,
            #[cfg(feature = "cellular")]
            cell: crate::cell::Handset::default(),
            rest,
            words,
            clocks: Bells::default(),
            ms: 0,
            second: 0,
            dated: false,
            loss: None,
            testing: None,
            card_failed: None,
            turns: Turns::default(),
            mail_problem: None,
            drain: Drain::default(),
            drain_flash: None,
            mixed: RefCell::new(Mixed::NEW),
            contact_out: None,
        }
    }

    /// One short piece of waiting work. Call it while nothing else happens,
    /// and again at once unless it is [`Work::Idle`].
    pub fn work(&mut self) -> Work {
        if self.console.hosts.is_changed() || self.console.snippets.is_changed() {
            self.kept.hosts_since.get_or_insert(self.ms);
        }
        if self.map.downloads.is_changed() {
            self.kept.settings_since.get_or_insert(self.ms);
        }
        let rested = |since: Option<u64>| since.is_some_and(|t| self.ms.saturating_sub(t) >= REST_MS);
        if self.kept.saving || rested(self.kept.hosts_since) || rested(self.kept.settings_since) {
            self.keep_some();
            return Work::More;
        }
        if self.games.work(self.ms) {
            return Work::More;
        }
        if self.drain_flash.is_some() && self.drain.is_due(self.ms) {
            self.keep_drain();
            return Work::More;
        }
        if self.rune.work(&mut self.organiser) || self.mail.work(&mut self.talk) {
            return Work::More;
        }
        match self.organiser.work() {
            Work::Idle if self.mail.tidy(&self.talk) => Work::More,
            done => done,
        }
    }

    /// There is a card in the slot now, perhaps another one; or there is none.
    /// The player hears of it from whoever has the card, by
    /// `hand_music::Reader::set_card`.
    pub fn set_card(&mut self, there: bool) {
        self.next_list.clear();
        self.care.set_card(there);
        self.updates.set_card();
        self.backups.set_card(there);
        self.exchange.set_card(self.words);
        self.rune.set_card(self.words);
        self.contact_out = None;
        self.vpn.set_card(there, self.words);
        self.folder.set_card(there);
        self.reader.set_card(there);
        self.gallery.set_card(there);
        self.dictaphone.set_card(there);
        self.map.set_card(there);
        self.console.set_card();
    }

    /// Writes a report that waits for the card. True if there was one.
    async fn report_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let Some(report) = self.care.due() else { return false };
        let text = match report {
            Report::Crash => self.rest.crash().map_or_else(Str::new, |c| care::crash_text(&c)),
            Report::Test => hand_apps::hardware_summary(self, self.words),
        };
        self.care.write(card, self.words, report, &text).await;
        true
    }

    /// One short piece of work on the card. Call it as [`Joined::work`], with
    /// the file system that [`Joined::set_card`] is about.
    pub async fn card_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Work {
        // Without a clock a file gets the time that `hand-fs` takes for none.
        if self.rest.knows_time() {
            let DateTime { year, month, day, hour, minute, .. } = self.rest.now();
            let t = hand_fs::DateTime { year, month, day, hour, minute, second: 0, centis: 0 };
            card.set_time(t);
            self.music.set_time(t);
        }
        // With the screen dark somebody comes here only every ten seconds, so
        // a track does not wait for its turn.
        if self.map.walks.is_due(&self.map.recorder, self.ms) {
            let done = self.card_turn(User::Walks, card).await;
            if done != Work::Idle {
                return done;
            }
        }
        if self.report_step(card).await
            || self.app_step(card).await
            || self.contact_step(card).await
            || self.vpn_step(card).await
        {
            return Work::Changed;
        }
        if self.care.is_ending() {
            return self.end_step(card).await;
        }
        if self.care.is_closed() {
            return Work::Idle;
        }
        let done = self.vpn.search.step(card, self.folder.scratch()).await;
        if done != Work::Idle {
            return done;
        }
        let Turns { next, front, was_front } = self.turns;
        let first = front.filter(|_| !was_front);
        for i in 0..=USERS.len() {
            let (user, at) = match (i, first) {
                (0, None) => continue,
                (0, Some(f)) => (f, next),
                _ => {
                    let at = (next + i - 1) % USERS.len();
                    (USERS[at], at + 1)
                }
            };
            let done = self.card_turn(user, card).await;
            if done != Work::Idle {
                self.turns = Turns { next: at, front, was_front: i == 0 };
                return done;
            }
        }
        self.turns.was_front = false;
        if self.vpn.search.is_looking() { Work::More } else { Work::Idle }
    }

    /// What the owner would lose if the card went now.
    pub(crate) fn card_held(&self) -> Option<Held> {
        if self.updates.is_at_work() {
            Some(Held::Update)
        } else if self.backups.is_at_work() {
            Some(Held::Backup)
        } else if self.dictaphone.is_busy() {
            Some(Held::Recording)
        } else if self.map.trip().is_some() {
            Some(Held::Track)
        } else if self.folder.is_copying() {
            Some(Held::Copy)
        } else if self.exchange.is_writing() {
            Some(Held::Export)
        } else if self.console.far.ferry().is_some() {
            Some(Held::Ferry)
        } else {
            self.care.takes_a_file.then_some(Held::Computer)
        }
    }

    /// Ends all that has the card, or says why not.
    fn leave_card(&mut self, goal: Goal) {
        // Nor may a computer that has the port help itself to the card.
        let typed = (goal != Goal::Eject && self.care.is_typed).then_some(Held::Typed);
        if self.care.leave(goal, self.card_held().or(typed), self.ms, self.words) {
            if lend::BUILT && goal == Goal::Lend {
                self.lend.closing();
            }
            // Lists and small pictures can be made again. A picture that is
            // being made is dropped, since nobody wants it now.
            self.next_list.clear();
            self.gallery.set_card(false);
            self.dictaphone.set_card(false);
            self.reader.leave();
        }
    }

    /// The owner has agreed to this build, or to the one from before the last
    /// update. The device restarts for it, and has
    /// no time for the card meanwhile, so what they would lose comes first.
    fn install_update(&mut self, build: Option<u32>) {
        // It goes to the same place as what a restore needs, or has left.
        let held = self.card_held().or(self.backups.holds_slot().then_some(Held::Backup));
        match held {
            Some(why) => self.care.refuse(self.words.eject_held[why as usize]),
            None => {
                self.music.pause();
                match build {
                    Some(build) => self.updates.install(build),
                    None => self.updates.go_back(),
                }
            }
        }
    }

    /// One short piece of what is left before the card may go: what the owner
    /// has deleted, moved or written goes onto it.
    async fn end_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Work {
        for user in [User::Folder, User::Reader, User::Walks, User::Ferry] {
            if self.card_turn(user, card).await == Work::Idle {
                continue;
            }
            if self.care.is_late(self.ms) {
                self.card_stays(false);
                return Work::Changed;
            }
            return Work::More;
        }
        self.care.closed();
        Work::Changed
    }

    /// The file system is closed, everything is written, and the card can be
    /// taken out. Until [`Joined::set_card`] there is none.
    pub fn card_is_out(&mut self) {
        self.set_card(false);
        self.care.out(self.words);
    }

    /// The card was formatted, as [`Care::formats`] asks for, or could not be.
    /// Until [`Joined::set_card`] there is none.
    pub fn card_is_formatted(&mut self, done: Result<(), NotFormatted>) {
        self.set_card(false);
        self.care.formatted(done, self.words);
    }

    /// The card is used as before: something of the owner's has begun since
    /// they asked, or it is too busy, or (`failed`) not all could be written.
    pub fn card_stays(&mut self, failed: bool) {
        let why = match self.card_held() {
            _ if failed => self.words.eject_failed,
            Some(why) => self.words.eject_held[why as usize],
            None => self.words.eject_busy,
        };
        // It is as it was, also if nothing could be read.
        let is_unreadable = self.care.is_unreadable;
        self.set_card(!is_unreadable);
        self.care.is_unreadable = is_unreadable;
        self.care.refuse(why);
        self.lend.stays();
    }

    /// Nobody of ours has the card any more, as [`Care::lends`] asks for, and a
    /// computer gets it. Until [`Joined::set_card`] there is none.
    pub fn card_is_lent(&mut self) {
        self.set_card(false);
        self.care.lent();
        self.lend.begins(self.ms);
    }

    /// The computer has read and written so many bytes, and is there or not.
    pub fn card_is_used(&mut self, read: u64, written: u64, is_there: bool) {
        self.lend.goes(read, written, is_there, self.ms);
    }

    /// It does not see the card any more, and HandOS looks at it.
    pub fn card_comes_back(&mut self) {
        self.lend.ended();
    }

    /// The card is there again; [`Joined::set_card`] comes next, as for any.
    pub fn card_is_back(&mut self, why: Back, health: Health) {
        self.lend.over(why, health);
        self.care.tell(Notice::Told(self.words.lend_back));
    }

    /// One short piece of work of one of them.
    async fn card_turn<D: BlockDevice>(&mut self, user: User, card: &mut Volume<'_, D>) -> Work {
        let next = &mut self.next_list;
        let mut done = match user {
            User::Folder => {
                let now = self.rest.knows_time().then(|| self.rest.now().moment());
                self.folder.step(card, next, now).await
            }
            User::Reader => self.reader.step(card).await,
            User::Gallery => self.gallery.step(card, next).await,
            User::Recordings => self.dictaphone.step(card, next).await,
            User::Walks => {
                let Map { walks, recorder, .. } = &mut self.map;
                walks.step(card, next, recorder, self.ms).await.unwrap_or_else(|full| {
                    self.card_failed = Some(full);
                    Work::Changed
                })
            }
            User::Copy => self.folder.copy_step(card).await,
            User::Ferry => self.console.far.step(card).await,
            User::Inside => self.console.inside_step(card).await,
            User::Count => self.folder.count_step(card).await,
        };
        let reads = match user {
            User::Folder => self.folder.is_reading(),
            User::Gallery => self.gallery.is_reading(),
            User::Recordings => self.dictaphone.is_reading(),
            User::Walks => self.map.walks.is_reading(),
            _ => false,
        };
        if !reads && self.next_list.leave(user) && done == Work::Idle {
            // Somebody who was asked before may have waited for it.
            done = Work::More;
        }
        if self.folder.take_changed() {
            self.lists_changed();
        }
        self.card_failed = self.folder.take_failed().or(self.card_failed);
        done
    }

    /// Something else than these services has made or removed files, or put
    /// some into the trash: the lists that were made before are made again.
    pub fn files_changed(&mut self) {
        self.folder.look_again();
        self.lists_changed();
    }

    pub(crate) fn lists_changed(&mut self) {
        self.reader.look_again();
        self.gallery.look_again();
        self.dictaphone.look_again();
        self.map.look_again();
    }

    /// The screen that the owner sees, whenever it may be another one. Its work
    /// on the card goes first.
    pub fn look_at(&mut self, screen: hand_apps::Id) {
        use hand_apps::Id;
        self.turns.front = match screen {
            Id::Books | Id::Page | Id::Contents => Some(User::Reader),
            Id::Pictures | Id::Picture => Some(User::Gallery),
            Id::Recorder => Some(User::Recordings),
            Id::Maps | Id::MapPlaces | Id::Track | Id::TrackShow => Some(User::Walks),
            Id::Files | Id::Trash | Id::AppAsks => Some(User::Folder),
            _ => None,
        };
        self.next_list.front = self.turns.front;
        self.map.set_look(if self.rest.pref(Pref::TrailMap) != 0 { MapLook::Trail } else { MapLook::Street });
        self.map.online.watch(matches!(screen, Id::Maps | Id::Track | Id::MapSave | Id::TrackShow));
        // An app from a file is there as long as somebody decides on it. What
        // comes over the page by itself does not end that.
        let decides = matches!(screen, Id::Received | Id::Code | Id::GoTo | Id::Output)
            || matches!(screen, Id::Reference | Id::RefModule | Id::RefPage);
        if !decides && !matches!(screen, Id::Lock | Id::Pin | Id::Alarm | Id::InCall) {
            self.drop_visitors();
        }
    }

    /// The screen that the owner sees has work on the card.
    pub(crate) fn shows_card(&self) -> bool {
        self.turns.front.is_some()
    }

    /// Once after something could not be written to the card: true if it is
    /// full.
    pub fn card_failed(&mut self) -> Option<bool> {
        self.card_failed.take()
    }

    /// What there is to say about the last thing that was asked of the card as
    /// a whole.
    pub fn card_news(&mut self) -> Option<Notice> {
        self.care.take_news()
    }

    /// Carries news between the recorder's screens and its
    /// [`Tape`](crate::dictaphone::Tape), which had these.
    pub fn set_recording(&mut self, now: Option<Progress>, ended: Option<Ended>) {
        if let Some(why) = ended {
            self.card_failed = Some(why == Ended::CardFull);
        }
        self.dictaphone.set_progress(now);
        if ended == Some(Ended::CardFailed) {
            self.lose_tape();
        }
        self.tape_step();
    }

    /// The time for the name of a recording; of 1970 if nobody knows it, and
    /// then the [`Tape`](crate::dictaphone::Tape) counts instead.
    #[must_use]
    pub fn stamp(&self) -> Stamp {
        let DateTime { year, month, day, hour, minute, .. } = self.rest.now();
        Stamp { year, month, day, hour, minute, second: self.second }
    }

    /// Gives the system what was kept. Once, at the start.
    pub fn load(&mut self) {
        self.kept.settings.load(&mut self.rest);
        self.set_volume();
        self.kept.settings.load_maps(&mut self.map.downloads);
        if let Some(t) = self.kept.settings.timer() {
            self.clocks.load_timer(&t);
        }
        self.loss = self.kept.settings.erased();
        // The last wrong try counts before it is compared. If the power went
        // then, what it should have erased is still there.
        if self.rest.pref(Pref::EraseVault) != 0 && self.keeper.is_spent() {
            self.erase_locked();
        } else if self.loss.is_some_and(|l| !l.done) {
            self.settle_loss();
        }
        self.talk.set_name(&self.rest.mesh_name());
        self.console.hosts = self.kept.hosts.load();
        self.console.snippets = self.kept.hosts.load_snippets();
        self.console.set_columns(self.rest.pref(Pref::TermColumns) as usize);
        self.reader.set_large(large(&self.rest));
        self.reader.set_whole_card(self.rest.pref(Pref::BooksAnywhere) != 0);
        self.reader.set_by_title(self.rest.pref(Pref::BooksByTitle) != 0);
        self.rune.load(&mut self.organiser);
        self.open_mail();
    }

    /// Erases what is locked. What is written down for the owner decides
    /// nothing: if that fails, this goes on.
    fn erase_locked(&mut self) {
        let (there, now) = (self.organiser.locked_things(), self.organiser.utc());
        if there.is_any() {
            let l = self.loss.unwrap_or_default();
            // After a power cut it may be the rest of what was counted then.
            let add = |old: u16, new: u16| if l.done { old.saturating_add(new) } else { old.max(new) };
            self.loss = Some(Loss {
                done: false,
                at: if now == 0 || !l.done && l.at != 0 { l.at } else { now },
                secrets: add(l.secrets, there.secrets),
                private: add(l.private, there.private),
                paired: l.paired || there.paired,
            });
            _ = self.kept.settings.set_erased(self.loss.as_ref());
        }
        self.organiser.erase_locked();
        self.keeper.forget_before();
        if self.loss.is_some_and(|l| !l.done) {
            self.settle_loss();
        }
    }

    /// Takes back what is there still, so that the owner hears of nothing that
    /// was not erased.
    fn settle_loss(&mut self) {
        let Some(l) = self.loss else { return };
        let left = self.organiser.locked_things();
        let l = Loss {
            done: true,
            secrets: l.secrets.saturating_sub(left.secrets),
            private: l.private.saturating_sub(left.private),
            paired: l.paired && !left.paired,
            ..l
        };
        self.loss = Some(l).filter(Loss::is_any);
        _ = self.kept.settings.set_erased(self.loss.as_ref());
    }

    fn set_volume(&mut self) {
        self.music.set_volume(self.rest.level(Level::Volume).clamp(0, 100) as u8);
    }

    /// The messages can be read from the first unlocking on.
    fn open_mail(&mut self) {
        if self.mail.is_open() {
            return;
        }
        if let Some(key) = self.keeper.messages_key()
            && let Err(e) = self.mail.open(key, &mut self.talk)
        {
            self.mail_problem = Some(e);
        }
    }

    /// Writes down settings, hosts, programs, messages and games now. Call it, and
    /// [`Organiser::save`](crate::organiser::Organiser::save), before the
    /// device sleeps or switches off.
    pub fn keep(&mut self) {
        self.rune.prove(&mut self.organiser);
        self.rune.keep(&mut self.organiser);
        self.mail.save(&mut self.talk);
        while self.keep_some() {}
        self.games.keep();
        self.keep_drain();
    }

    /// In a frame of its own, since its buffer would count for all of `work`.
    #[inline(never)]
    fn keep_drain(&mut self) {
        let utc = Some(i64::from(self.organiser.utc())).filter(|t| *t != 0);
        let mut buf = [0; drain::SIZE];
        if let Some(b) = self.drain.write(self.ms, utc, &mut buf)
            && let Some(Ok(mut store)) = self.drain_flash.take().map(Drawer::mount)
        {
            // Nobody has to hear of it: what is lost is a chart.
            _ = store.put(DRAIN, b);
            self.drain_flash = Some(store.close());
        }
    }

    /// From now on the battery's last week is kept, and here. Once, at the
    /// start.
    ///
    /// # Errors
    /// Those of the flash. There is no such week then, and no estimate.
    pub fn open_drain(&mut self, flash: F) -> Result<(), kept::Error<F>> {
        let mut store = Drawer::mount(flash)?;
        if let Some(b) = store.get(DRAIN, &mut [0; drain::SIZE]) {
            self.drain.read(b);
        }
        self.drain_flash = Some(store.close());
        Ok(())
    }

    /// What is on now, a bit for each [`Was`].
    fn on_now(&self) -> u8 {
        let radio = |r| self.rest.radio(r).on == Some(true);
        let all = [
            (Was::Wifi, radio(Radio::Wifi)),
            (Was::Bluetooth, radio(Radio::Bluetooth)),
            (Was::Mesh, radio(Radio::Mesh)),
            (Was::Cellular, radio(Radio::Cellular)),
            (Was::Gps, radio(Radio::Gps)),
            (Was::Sound, Player::track(self).is_some_and(|t| !t.paused)),
        ];
        all.iter().fold(0, |on, (w, is_so)| on | u8::from(*is_so) << *w as u8)
    }

    /// One step of writing settings and hosts down. True if there is more.
    fn keep_some(&mut self) -> bool {
        let k = &mut self.kept;
        if k.settings_since.take().is_some() {
            k.saving = true;
            k.settings.begin_again();
        }
        let mut failed = false;
        if k.saving {
            match k.settings.save_some(&self.rest) {
                Ok(true) => return true,
                done => failed = done.is_err(),
            }
            k.saving = false;
            let timer = self.clocks.timer_bytes(self.organiser.utc().into());
            failed |= k.settings.set_timer(&timer).is_err();
        }
        failed |= self.map.downloads.is_changed() && k.settings.save_maps(&mut self.map.downloads).is_err();
        k.hosts_since = None;
        failed |= self.console.hosts.is_changed() && k.hosts.save(&mut self.console.hosts).is_err();
        let lines = &mut self.console.snippets;
        failed |= lines.is_changed() && k.hosts.save_snippets(lines).is_err();
        k.failed |= failed;
        false
    }

    /// True once if settings, hosts, messages or games could not be written down.
    pub fn not_kept(&mut self) -> bool {
        let mail = self.mail.not_kept();
        let nets = self.nets.not_kept() | self.keyboards.not_kept() | self.vpn.not_kept();
        let games = self.games.not_kept();
        core::mem::take(&mut self.kept.failed) || mail || nets || games
    }

    /// Why the messages cannot be read, though the device was unlocked. The
    /// mesh stays closed then. The flash is not touched.
    #[must_use]
    pub fn mail_problem(&self) -> Option<hand_pim::store::Error> {
        self.mail_problem
    }

    /// The time in seconds since 1970, the zone, and milliseconds since the
    /// start. Call it before each event. [`Zone::Floating`] means the zone that
    /// the owner has chosen, which is what a device says; a test may name
    /// another.
    pub fn set_time(&mut self, utc: i64, zone: Zone, ms: u64) {
        let zone = if zone == Zone::Floating { self.zone() } else { zone };
        let (before, here) = (self.organiser.here(), zone.rule(&ZoneRule::UTC));
        self.ms = ms;
        self.second = utc.rem_euclid(60) as u8;
        self.organiser.set_time(utc, zone, ms);
        self.keeper.set_time(utc, ms);
        self.tell_sync();
        self.rune.set_time(ms);
        let known = self.organiser.utc() != 0;
        let on = self.on_now();
        self.drain.tick(ms, known.then_some(utc), &self.rest.battery(), self.rest.on_usb(), on);
        // The time by itself says nothing if it counts from the start.
        self.clocks.set_time(if known { utc } else { 0 }, ms);
        self.talk.set_time(if known { utc } else { 0 }, zone, ms);
        self.talk.set_listening(self.rest.radio(Radio::Mesh).on == Some(true));
        if known && !core::mem::replace(&mut self.dated, true) {
            self.date_wakes();
        } else if known && before != here {
            let moved = |at: u32| here.to_utc(before.to_local(at.into()));
            self.rune.move_bells(|at| u32::try_from(moved(at)).unwrap_or(at));
            self.move_wakes();
        }
    }

    /// The zone that the owner has chosen, or UTC: for whatever has a clock of
    /// its own.
    #[must_use]
    pub fn zone(&self) -> Zone {
        zones::zone(self.rest.pref(Pref::Zone))
    }

    /// Seconds since 1970 as the owner's clock shows them: what a program in
    /// Rune gets.
    #[must_use]
    pub fn local(&self, utc: i64) -> i64 {
        utc + self.zone().rule(&ZoneRule::UTC).offset_at(utc)
    }

    /// Compares the code that was typed, if [`Joined::code_waits`]. This takes a
    /// second or two and [`Keeper::blocks`] of memory, which are wiped. The
    /// screens must hear [`Notice::Changed`](hand_apps::Notice::Changed)
    /// afterwards.
    pub fn check_code(&mut self, memory: &mut [Block]) {
        if self.has_stranger() {
            return;
        }
        if self.keeper.work(&mut self.organiser, memory) && self.rest.pref(Pref::EraseVault) != 0 {
            self.erase_locked();
        }
        self.open_mail();
        self.backup_opened();
    }

    /// Overwrites what secrets may have left on the stack, once after they
    /// were closed; otherwise it does nothing. Call it from the main loop of
    /// the interface after each event, and not from deeper, since nothing
    /// above the caller is wiped. `bottom` is the lowest address of its stack.
    ///
    /// With `off` it forgets every key first, also that of the messages, which
    /// a locked device keeps: for the moment before it switches off or starts
    /// anew, after [`Joined::keep`]. Memory outlives a restart.
    ///
    /// True if it did something.
    pub fn wipe_secrets(&mut self, bottom: usize, off: bool) -> bool {
        if off {
            self.keeper.forget();
            self.organiser.lock();
            self.console.forget();
        }
        let session = self.organiser.shared().is_some_and(Shared::take_unwiped);
        let due = self.keeper.take_unwiped() | session;
        if due {
            hand_vault::secret::wipe_stack(bottom);
        }
        due
    }

    /// Carries the terminals over SSH, each over its line; see
    /// [`Remote::exchange`](crate::remote::Remote::exchange). `online`: there is
    /// a network. `seen`: the terminal is on the screen. Call it after each event, also while locked, whenever
    /// [`ssh::Line::news`] says so, and at [`Joined::console_due`].
    pub fn exchange<M: RawMutex>(&mut self, lines: &[&ssh::Line<M>; SESSIONS], online: bool, seen: bool) -> bool {
        let card = self.folder.has_card() && !self.care.is_closed();
        self.console.card = card;
        self.console.is_locked = !self.keeper.is_open(Lock::Device);
        let Self { console, keeper, organiser, vpn, words, ms, .. } = self;
        if !keeper.is_open(Lock::Vault) {
            lines.iter().for_each(|l| l.lock(words.ssh_locked));
        }
        let why = if vpn.blocks() { words.vpn_down } else { words.ssh_offline };
        let offline = (!online).then_some(why);
        let mut news = false;
        for (k, line) in lines.iter().enumerate() {
            news |= console.exchange(k, line, offline, |key| keeper.key_seed(organiser, key), seen, *ms);
        }
        if let Some(what) = self.console.asks {
            let text = match what {
                Tell::Status => self.status_text(),
                Tell::Radios => self.radios_text(),
                Tell::Faults => self.faults_text(),
            };
            self.console.tell(&text);
            news = true;
        }
        self.console.exchange_files(card, self.words) | news
    }

    /// What the radios do, for the shell of the device: those that are built in.
    fn radios_text(&self) -> Str<800> {
        let mut out = Str::new();
        for r in Radio::ALL {
            let (name, r) = (self.words.radio(r), self.radio(r));
            if r.on.is_some() {
                _ = writeln!(out, "{name:<11}{}", r.detail);
            }
        }
        out
    }

    /// What has failed, for the shell of the device. It is what the page about
    /// it says, and no word of what the owner has written.
    fn faults_text(&self) -> Str<800> {
        match self.rest.crash() {
            Some(c) => care::crash_text(&c),
            None => text!("{}\n", self.words.inside_no_fault),
        }
    }

    /// How the device is, for its shell.
    fn status_text(&self) -> Str<800> {
        let mut out = Str::new();
        let [battery, card, free, wifi, now, since] = self.words.inside_status;
        _ = writeln!(out, "HandOS {}", self.rest.version());
        let b = self.rest.battery();
        if b.is_known() {
            let (v, mv) = (b.millivolts / 1000, b.millivolts % 1000 / 10);
            _ = writeln!(out, "{battery}{} %, {v}.{mv:02} V, {} mA", b.percent, b.milliamps);
        }
        if let Some(s) = self.card_space() {
            let size = |kb: u32| crate::inside::size(u64::from(kb) * 1024);
            _ = writeln!(out, "{card}{}{free}{}", size(s.all), size(s.free));
        }
        let w = self.radio(Radio::Wifi);
        if w.on.is_some() {
            _ = writeln!(out, "{wifi}{}", w.detail);
        }
        if self.rest.knows_time() {
            let t = self.rest.now();
            _ = writeln!(out, "{now}{}-{:02}-{:02} {:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute);
        }
        let minutes = self.ms / 60_000;
        _ = writeln!(out, "{since}{} h {} min", minutes / 60, minutes % 60);
        out
    }

    /// Milliseconds since the start.
    #[must_use]
    pub fn console_due(&self) -> Option<u64> {
        self.console.due()
    }

    /// Carries messages to and from [`post::run`](crate::post::run), as
    /// [`exchange`](Self::exchange) does for the terminal. The screens should
    /// hear of the notice.
    pub fn exchange_post<M: RawMutex>(&mut self, line: &post::Line<M>, online: bool) -> Option<Notice> {
        let news = self.talk.exchange(line, online);
        let news = self.mail.exchange(&mut self.talk, line, self.words).or(news);
        if let Some(number) = self.gallery.lacks() {
            self.mail.lay(number, line);
            self.gallery.has_laid(number);
        }
        news
    }

    /// From now on Wi-Fi is [`nets`]'s and not `rest`'s, which only says
    /// whether it is on. Once, at the start.
    ///
    /// # Errors
    /// Those of the flash. Networks can be joined all the same, but nothing
    /// about them is kept.
    pub fn open_networks(&mut self, flash: F) -> Result<(), kept::Error<F>> {
        let done = self.nets.open(flash);
        self.vpn.open(self.nets.drawer());
        done
    }

    /// The flash for the picture on the lock page, of [`wall::SIZE`](crate::wall::SIZE).
    pub fn open_wall(&mut self, flash: F) {
        self.wall.open(flash);
    }

    /// What networks know this device by.
    pub fn set_wifi_address(&mut self, address: [u8; 6]) {
        self.nets.address = Some(address);
    }

    /// The test of a network asks for this page. For tests of the test.
    pub fn set_test_page(&mut self, url: &'static str) {
        self.nets.page = url;
    }

    /// Carries orders to the radio of Wi-Fi and its answers back. Call it after
    /// each event, and at [`Joined::nets_due`]. `watched`: the list of networks
    /// is on the screen. True if the screen may show something else now.
    pub fn exchange_nets<M: RawMutex>(&mut self, line: &nets::Line<M>, watched: bool) -> bool {
        let on = self.rest.radio(Radio::Wifi).on == Some(true);
        let watched = watched || self.testing == Some(Test::Wifi);
        let time = (self.ms, self.organiser.utc().into());
        self.nets.exchange(line, on, watched, self.keeper.wifi().0, time)
    }

    /// Milliseconds since the start.
    #[must_use]
    pub fn nets_due(&self) -> Option<u64> {
        self.nets.due()
    }

    /// From now on somebody works the radio of Bluetooth. Once, at the start.
    ///
    /// # Errors
    /// Those of the flash. Keyboards can be paired all the same, but nothing
    /// about them is kept.
    pub fn open_keyboards(&mut self, flash: F) -> Result<(), kept::Error<F>> {
        self.keyboards.open(flash)
    }

    /// Carries orders to the radio of Bluetooth and its answers back, but not
    /// the keys: those are the shell's. Call it after each event, and at
    /// [`Joined::keyboards_due`]. The screens should hear of the notice.
    pub fn exchange_keyboards<M: RawMutex>(
        &mut self,
        line: &keyboards::Line<M>,
        now: keyboards::Now,
    ) -> Option<Notice> {
        let on = self.rest.radio(Radio::Bluetooth).on == Some(true);
        let (sealer, mut dice) = self.keeper.wifi();
        let out = self.keyboards.exchange(line, on, now, sealer.as_ref(), &mut dice);
        if out.rests { Some(Notice::Told(self.words.keyboard_rests)) } else { out.changed.then_some(Notice::Changed) }
    }

    /// Milliseconds since the start.
    #[must_use]
    pub fn keyboards_due(&self) -> Option<u64> {
        self.keyboards.due()
    }

    /// Carries downloads, and what programs fetch, to and from
    /// [`fetch::run`]. `online`: there is a network that can be used. Call it
    /// after each event and whenever [`fetch::Line::news`] says so. True if the
    /// screen may show something else now.
    pub fn exchange_net<M: RawMutex>(&mut self, line: &fetch::Line<M>, online: bool) -> bool {
        self.rune.browse(line, online, self.words);
        self.map.downloads.set_blocked(self.vpn.blocks());
        let why = if self.vpn.blocks() { self.words.vpn_waits } else { self.words.no_network };
        let net = updates::Net {
            offline: (!online).then_some(why),
            by_itself: self.rest.pref(Pref::LookForUpdates) == LOOKS,
            early: self.rest.pref(Pref::EarlyVersions) != 0,
        };
        let new = self.updates.exchange(line, net, self.ms, self.words);
        let offline = (!online).then_some(why);
        let utc = if self.rest.knows_time() { self.organiser.utc() } else { 0 };
        let wants = self.rest.pref(Pref::OnlineMap) != 0;
        let new = new | self.nets.ask_outside(line, online);
        let new = new | self.map.exchange(line, (wants, offline), (self.ms, utc));
        self.map.downloads.exchange(line, online, self.ms) | new
    }

    /// Call it while somebody waits for the memory that cutting out an area
    /// has borrowed: an area that is in work leaves with the next
    /// [`Joined::exchange_net`], and goes on some seconds after the last call.
    pub fn make_room(&mut self) {
        self.map.downloads.make_room(self.ms);
    }

    /// One short piece of the downloads' work on the card. Call it with
    /// [`Joined::card_step`].
    pub async fn serve_net<M: RawMutex, D: BlockDevice>(
        &mut self,
        line: &fetch::Line<M>,
        desk: &mut fetch::Desk,
        card: &mut Volume<'_, D>,
    ) -> Work {
        if line.is_free() && desk.tidy(card, &mut self.map.downloads).await == Work::Changed {
            return Work::Changed;
        }
        line.serve(desk, card).await
    }

    /// An SSH key says which hosts it opens.
    fn with_use(&self, mut s: Secret) -> Secret {
        if s.kind == SecretKind::Key {
            let mut sep = self.words.used_by;
            for f in (0..).map_while(|i| self.console.hosts.get(i)).map(|h| h.form).filter(|f| f.key == Some(s.id)) {
                _ = write!(s.sub, "{sep}{}", if f.name.is_empty() { f.address.as_str() } else { &f.name });
                sep = ", ";
            }
        }
        s
    }

    /// Whether a computer may do anything now.
    fn tell_sync(&self) {
        if let Some(shared) = self.organiser.shared() {
            shared.set_open(self.is_open(Lock::Device) && self.is_open(Lock::Notes));
        }
    }

    /// Something to be kept was learned outside.
    pub fn has_learned(&mut self) {
        self.setting_changed();
    }

    /// Sets the mesh as the owner has chosen. `on`: its radio is switched on, and sends. Gives how that is to be set;
    /// `None` if it may not send.
    #[cfg(feature = "mesh-sends")]
    pub fn tune_mesh(&mut self, on: bool) -> Option<crate::air::Plan> {
        let plan = crate::air::Plan::chosen(&self.rest).filter(|p| on && p.air().is_some());
        if let Some(p) = &plan {
            self.talk.set_link(p.timing(), p.link.spreading as u8, p.path_hash_size);
        }
        self.talk.set_silent(plan.is_none());
        plan
    }

    pub(crate) fn setting_changed(&mut self) {
        self.kept.settings_since = Some(self.ms);
    }
}

/// `method(arguments) -> result` of a trait, answered by a part of the whole.
macro_rules! forward {
    ($to:ident: $tr:ident { $($body:tt)* }) => {
        impl<F: NorFlash, R: Rest> $tr for Joined<'_, F, R> { forward!(@ $to $($body)*); }
    };
    (@ $to:ident) => {};
    (@ $to:ident &$f:ident($($a:ident: $t:ty),*) $(-> $r:ty)?; $($more:tt)*) => {
        fn $f(&self $(, $a: $t)*) $(-> $r)? { self.$to.$f($($a),*) }
        forward!(@ $to $($more)*);
    };
    (@ $to:ident $f:ident($($a:ident: $t:ty),*) $(-> $r:ty)?; $($more:tt)*) => {
        fn $f(&mut self $(, $a: $t)*) $(-> $r)? { self.$to.$f($($a),*) }
        forward!(@ $to $($more)*);
    };
    // Whatever is not forwarded as it is.
    (@ $to:ident = $($own:tt)*) => { $($own)* };
}

/// The two halves of the trash as one list: for each thing on the card, how many
/// records were deleted after it. Found once, since each look at a record's
/// time reads the flash.
struct Mixed {
    of: Option<(u32, u32, usize)>,
    before: [u16; waste::MOST],
    len: usize,
}

impl Mixed {
    const NEW: Self = Self { of: None, before: [0; waste::MOST], len: 0 };

    fn update<F: NorFlash>(&mut self, organiser: &Organiser<'_, F>, card: &waste::Bin) {
        // Before the epoch: this may put something away first.
        let records = organiser.thrown();
        let now = Some((organiser.trash_epoch(), card.revision(), records));
        if self.of == now {
            return;
        }
        (self.of, self.len) = (now, card.things());
        let key = |m: Option<Moment>| m.map(|m| (m.day, m.minute));
        let mut low = 0;
        for (k, before) in self.before[..self.len].iter_mut().enumerate() {
            let at = key(card.get(k).and_then(|t| t.since).map(|s| s.0));
            // Both lists begin with the last one.
            let mut high = records;
            while low < high {
                let middle = usize::midpoint(low, high);
                if key(organiser.thrown_when(middle)) > at { low = middle + 1 } else { high = middle }
            }
            *before = low as u16;
        }
    }
}

forward!(organiser: Records {
    add(what: Record, at: Moment) -> u32;
    trash(what: Record, id: u32);
    restore(what: Record, id: u32) -> bool;
    drop_blank(id: u32) -> bool;
    text(f: Field, id: u32) -> Option<&mut dyn TextBuf>;
    &category(what: Record, i: usize) -> Option<Str<24>>;
    make_category(what: Record, name: &str) -> Option<u8>;
    name_category(what: Record, i: u8, name: &str) -> bool;
    &category_of(what: Record, id: u32) -> Option<u8>;
    set_category(what: Record, id: u32, i: Option<u8>);
    show_category(what: Record, i: Option<u8>);
    &shown_category(what: Record) -> Option<u8>;
    &is_private(what: Record, id: u32) -> Option<bool>;
    set_private(what: Record, id: u32, on: bool) -> bool;
    &hides(what: Record) -> bool;
});

impl<F: NorFlash, R: Rest> Trash for Joined<'_, F, R> {
    fn thrown(&self) -> usize {
        self.organiser.thrown() + self.folder.trash().things()
    }
    fn thrown_at(&self, i: usize) -> Option<Thrown> {
        // How many things of the card come before it.
        let mut mixed = self.mixed.borrow_mut();
        mixed.update(&self.organiser, self.folder.trash());
        let k = mixed.before[..mixed.len].iter().enumerate().take_while(|(k, n)| k + usize::from(**n) < i).count();
        if k < mixed.len && k + usize::from(mixed.before[k]) == i {
            return self.folder.trash().get(k);
        }
        self.organiser.thrown_at(i - k)
    }
    fn bring_back(&mut self, what: Waste, id: u32) -> bool {
        match what {
            Waste::Program => self.bring_back_program(id),
            w if w.is_on_card() => self.folder.trash_mut().bring_back(id),
            _ => self.organiser.bring_back(what, id),
        }
    }
    fn drop_thrown(&mut self, what: Waste, id: u32) {
        if what.is_on_card() {
            self.folder.trash_mut().drop_for_good(id);
        } else {
            self.organiser.drop_thrown(what, id);
        }
    }
    fn empty_trash(&mut self) {
        self.organiser.empty_trash();
        self.folder.trash_mut().empty();
    }
    fn trash_on_card(&self) -> u64 {
        self.folder.trash().bytes()
    }
}

forward!(organiser: Agenda {
    &event(day: Day, i: usize) -> Option<Event>;
    &parts(day: Day) -> u8;
    &next_busy(day: Day) -> Option<Day>;
    &last_busy(day: Day) -> Option<Day>;
    &times(id: u32) -> Option<Times>;
    set_times(id: u32, t: Times);
    take_out(id: u32, day: Day) -> Option<u32>;
    split(id: u32, day: Day) -> Option<u32>;
    leave_out(id: u32, day: Day);
    = fn alarm(&self) -> Option<Alarm> {
        self.alarm_shown()
    }
    fn snooze(&mut self, minutes: u16) {
        self.snooze_shown(minutes);
    }
    fn stop_alarm(&mut self) {
        self.stop_shown();
    }
});
forward!(organiser: Contacts {
    look_up(what: &str);
    &contacts() -> usize;
    &contact_row(i: usize) -> Option<ContactRow>;
    set_contact(id: u32, c: &Contact);
    contact_code(id: u32) -> Option<ContactCode<'_>>;
    = fn save_contact(&mut self, id: u32) -> bool {
        let ready = self.folder.has_card() && self.contact_out.is_none();
        if ready {
            self.contact_out = Some(id);
        }
        ready
    }
    fn contact(&self, id: u32) -> Option<Contact> {
        let mut c = self.organiser.contact(id)?;
        let mesh = self.organiser.mesh_of(id).and_then(|m| self.talk.whose_key(&parse_key(&m)?));
        if let Some((chat, heard)) = mesh {
            (c.chat, c.heard) = (Some(chat), heard);
        } else if let Some(address) = self.organiser.mesh_of(id).and_then(|m| parse_address(&m)) {
            c.chat = self.talk.with_address(&address);
        }
        Some(c)
    }
});
forward!(organiser: Tasks {
    &tasks() -> usize;
    &task_row(i: usize) -> Option<Task>;
    &task(id: u32) -> Option<Task>;
    set_task(id: u32, t: &Task);
    show_done(show: bool);
    &shows_done() -> bool;
});
forward!(organiser: Notes {
    &notes() -> usize;
    &note(i: usize) -> Option<NoteHead>;
    &note_head(id: u32) -> Option<NoteHead>;
    set_note_category(id: u32, i: Option<u8>);
    note_text(id: u32) -> Option<&mut dyn TextBuf>;
    add_note() -> u32;
    copy_note(id: u32) -> Option<u32>;
    trash_note(id: u32);
    restore_note(id: u32);
});
forward!(organiser: Finder {
    = fn find(&self, what: &str, hit: &mut dyn FnMut(Hit)) {
        self.organiser.find(what, hit);
        self.talk.find(what, &|number, f| self.mail.with_text(number, f), hit);
        self.map.find(what, hit);
    }
});

impl<F: NorFlash, R: Rest> FarFiles for Joined<'_, F, R> {
    fn open_host_files(&mut self, i: usize) -> bool {
        self.console.open_files(i)
    }
    fn is_for_files(&self) -> bool {
        self.console.is_for_files()
    }
    fn host_folder(&self) -> Str<96> {
        self.console.far.folder()
    }
    fn host_folder_opened(&self) -> (u32, usize) {
        self.console.far.opened()
    }
    fn host_is_busy(&self) -> bool {
        self.console.far.is_busy()
    }
    fn host_files(&self) -> usize {
        self.console.far.len()
    }
    fn more_host_files(&self) -> bool {
        self.console.far.has_more()
    }
    fn host_file(&self, i: usize) -> Option<FarRow> {
        self.console.far.row(self.console.room(), i)
    }
    fn open_host_file(&mut self, id: u32) -> bool {
        let (far, room) = self.console.files();
        far.enter(room, id)
    }
    fn leave_host_folder(&mut self) -> bool {
        self.console.far.leave()
    }
    fn make_host_folder(&mut self, name: &str) -> Result<(), NameFault> {
        let (far, room) = self.console.files();
        far.make_folder(room, name)
    }
    fn rename_host_file(&mut self, id: u32, name: &str) -> Result<(), NameFault> {
        let (far, room) = self.console.files();
        far.rename(room, id, name)
    }
    fn delete_host_file(&mut self, id: u32) -> bool {
        let (far, room) = self.console.files();
        far.delete(room, id)
    }
    fn send_to_host(&mut self, replace: bool) -> bool {
        // After a question it is the same one again.
        let source = if replace { None } else { self.folder.to_send() };
        self.console.far.send(source, replace)
    }
    fn ferry(&self) -> Option<Ferry> {
        self.console.far.ferry()
    }
    fn stop_ferry(&mut self) {
        self.console.far.stop();
    }
    fn host_news(&mut self) -> Option<FarNews> {
        self.console.far.take_news()
    }
}

forward!(console: Console {
    &host_form(i: usize) -> Option<HostForm>;
    &host_id(i: usize) -> Option<u8>;
    &host_exchange(i: usize) -> Option<Exchange>;
    set_host(i: usize, h: &HostForm) -> bool;
    trash_host(i: usize);
    restore_host();
    &host_in_use() -> Option<usize>;
    reconnect();
    mark_console(x: i32, y: i32, begin: bool);
    unmark_console();
    &copy_console(out: &mut dyn fmt::Write);
    connect(i: usize) -> bool;
    &session(k: usize) -> Option<SessionRow>;
    &session_in_use() -> usize;
    use_session(k: usize);
    &link() -> Link;
    trust_key();
    replace_key(typed: &str) -> bool;
    connect_anyway(always: bool);
    answer_host(answer: &str);
    disconnect();
    &name() -> Str<32>;
    set_wide(wide: bool, large: bool);
    &console_size() -> (usize, usize);
    &snippet(i: usize) -> Option<Snippet>;
    set_snippet(i: usize, line: &str) -> bool;
    trash_snippet(i: usize);
    restore_snippet();
    &draw_console(c: &mut Canvas<'_>, y: i32);
    type_key(k: Key);
    paste_console(text: &str) -> bool;
    scroll_console(rows: i32);
    = fn host(&self, i: usize) -> Option<Host> {
        let mut h = self.console.host(i)?;
        let form = self.console.host_form(i);
        if form.is_some_and(|f| f.telnet) {
            _ = write!(h.detail, "{}", self.words.by_telnet);
        }
        if let Some(via) = form.and_then(|f| f.via) {
            let jump = self.console.hosts.find(via).and_then(|i| self.console.host(i));
            _ = write!(h.detail, "{}{}", self.words.by_jump, jump.map_or("?".into(), |j| j.name));
            return Some(h);
        }
        // How one gets in; a key by its name only while the vault is open.
        match form.filter(|f| !f.telnet).map(|f| f.key) {
            Some(Some(key)) => match self.secret_by_id(key) {
                Some(k) => _ = write!(h.detail, "{} “{}”", self.words.by_key, k.title),
                None => _ = write!(h.detail, "{}", self.words.by_key),
            },
            Some(None) => _ = write!(h.detail, "{}", self.words.by_password),
            None => {}
        }
        Some(h)
    }
    fn set_columns(&mut self, i: usize) {
        self.rest.set_pref(Pref::TermColumns, i as i32);
        self.setting_changed();
        self.console.set_columns(i);
    }
});
forward!(talk: Messages {
    &unread() -> u32;
    &unread_from() -> Str<48>;
    &chats() -> usize;
    &chat_row(i: usize) -> Option<Chat>;
    &chat(id: u32) -> Option<Chat>;
    &whereabouts(chat: u32) -> Option<World>;
    &limit(chat: u32) -> usize;
    &has_unsent(chat: u32) -> bool;
    send_again(chat: u32) -> bool;
    mark_read(chat: u32);
    delete_chat(chat: u32);
    restore_chat() -> bool;
    = fn message(&self, chat: u32, back: usize) -> Option<Line> {
        self.talk.message(chat, back).or_else(|| {
            let (stored, back) = self.talk.in_store(chat, back)?;
            self.mail.older(stored, back).map(|k| self.talk.line(&k))
        })
    }
    // A radio that only listens takes nothing: it would wait for ever. This is
    // the only way in for whatever the owner writes.
    fn can_write(&self, chat: u32) -> bool {
        let net = self.talk.chat(chat).map(|c| c.net);
        net.is_some_and(|n| match n {
            Net::Reticulum => true,
            // It waits until there is a network.
            Net::Sms => self.rest.has(Part::Modem),
            Net::MeshCore => self.rest.built(Feature::Pref(Pref::Region)),
        })
    }
    fn letter(&mut self, number: u32) -> Option<&mut dyn TextBuf> {
        // Its messages go a little later than the conversation.
        self.letter_chat(number)?;
        self.mail.letter(number)
    }
    fn send_picture(&mut self, chat: u32, i: usize, turn: u8) -> bool {
        // By radio it would be far too long.
        if self.talk.chat(chat).is_none_or(|c| c.net != Net::Reticulum) {
            return false;
        }
        let Self { gallery, mail, talk, .. } = self;
        let Some((w, h)) = gallery.mail_picture(i, turn) else { return false };
        let bits = |x: usize, y: usize| gallery.mail_picture_row(y as i32).get(x).copied().unwrap_or(0);
        mail.send_picture(talk, chat, |out| png::write(w as usize, h as usize, bits, out))
    }
    fn letter_chat(&self, number: u32) -> Option<u32> {
        self.talk.letter_chat(self.mail.chat_of(number)?)
    }
    fn draft(&mut self, chat: u32) -> Option<&mut dyn TextBuf> {
        if self.can_write(chat) { self.talk.draft(chat) } else { None }
    }
    fn send(&mut self, chat: u32) {
        if self.can_write(chat) {
            self.mail.send(&mut self.talk, chat);
        }
    }
    fn send_position(&mut self, chat: u32) {
        if self.can_write(chat) {
            self.talk.send_position(chat);
        }
    }
});
forward!(talk: MeshNet {
    &nodes() -> usize;
    &listening() -> Option<u32>;
    &node(i: usize) -> Option<Node>;
    &channels() -> usize;
    &channel(i: usize) -> Option<Channel>;
    &channel_by_id(id: u32) -> Option<Channel>;
    set_channel(id: u32, notify: u8, share_position: bool);
    new_key(id: u32);
    leave(id: u32);
    keep_node(id: u32);
    delete_node(id: u32);
    = fn trace(&mut self, i: usize) -> Traced {
        if self.rest.built(Feature::Pref(Pref::Region)) { self.talk.trace(i) } else { Traced::No }
    }
    #[cfg(feature = "mesh-sends")]
    fn air(&self) -> Option<Air> {
        crate::air::Plan::chosen(&self.rest)?.air()
    }
    #[cfg(feature = "mesh-sends")]
    fn preset(&self, region: i32, i: usize) -> Option<&'static str> {
        crate::air::preset(region, i)
    }
    #[cfg(feature = "mesh-sends")]
    fn introduce(&mut self) -> bool {
        MeshNet::introduce(&mut self.talk)
    }
    #[cfg(feature = "mesh-sends")]
    fn my_link(&self) -> Str<224> {
        self.talk.my_link()
    }
    #[cfg(feature = "mesh-sends")]
    fn make_channel(&mut self, name: &str) -> Option<u32> {
        self.talk.make_channel(name)
    }
    #[cfg(feature = "mesh-sends")]
    fn add_by_text(&mut self, text: &str, name: &str) -> Added {
        self.talk.add_by_text(text, name)
    }
    #[cfg(feature = "mesh-sends")]
    fn invitation(&self, channel: u32) -> Str<224> {
        self.talk.invitation(channel)
    }
    #[cfg(feature = "mesh-sends")]
    fn link_code(&self, link: &str, draw: &mut dyn FnMut(&hand_qr::Code<'_>)) {
        self.mail.with_page(|page| {
            let (work, out) = page.split_at_mut(hand_qr::WORK);
            if let Some(code) = hand_qr::encode(link.as_bytes(), work, out) {
                draw(&code);
            }
            page.fill(0);
        });
    }
    #[cfg(feature = "mesh-sends")]
    fn way(&self, node: u32) -> Option<Way> {
        self.talk.way(node)
    }
    #[cfg(feature = "mesh-sends")]
    fn trace_step(&self, node: u32, i: usize) -> Option<(Str<32>, i8)> {
        self.talk.trace_step(node, i)
    }
    #[cfg(feature = "mesh-sends")]
    fn log_in(&mut self, node: u32, password: &str) -> bool {
        self.talk.log_in(node, password)
    }
    #[cfg(feature = "mesh-sends")]
    fn ask_status(&mut self, node: u32) -> bool {
        self.talk.ask_status(node)
    }
    #[cfg(feature = "mesh-sends")]
    fn find_way(&mut self, node: u32) -> bool {
        self.talk.find_way(node)
    }
    #[cfg(feature = "mesh-sends")]
    fn forget_way(&mut self, node: u32) {
        self.talk.forget_way(node);
    }
});
forward!(talk: Post {
    set_server(server: &str, port: u16);
    set_post(on: bool, by_itself: bool, strangers: bool);
    make_identity();
    forget_identity();
    announce();
    write_to(address: &str, name: &str) -> Option<u32>;
    = fn post(&self) -> PostState {
        let mut post = self.talk.post();
        if post.way == PostWay::Offline && self.vpn.blocks() {
            post.way = PostWay::Blocked;
        }
        post
    }
});

forward!(rest: Device {
    &now() -> DateTime;
    &knows_time() -> bool;
    &version() -> &str;
    &build() -> u32;
    &started() -> u8;
    &drift() -> Option<[u8; 4]>;
    set_drift(kept: [u8; 4]);
    &flag(f: Flag) -> bool;
    &level(l: Level) -> i32;
    act(a: Action);
    set_usb(u: UsbUse);
    &on_usb() -> bool;
    = fn words(&self) -> &'static Strings {
        self.words
    }
    fn set_words(&mut self, words: &'static Strings) {
        self.words = words;
        self.rest.set_words(words);
        self.organiser.set_words(words);
        self.map.set_words(words);
        self.console.set_inside(words);
        self.dictaphone.set_word(words.recording);
    }
    fn minutes_up(&self) -> u32 {
        u32::try_from(self.ms / 60_000).unwrap_or(u32::MAX)
    }
    fn built(&self, f: Feature) -> bool {
        match f {
            Feature::Pref(Pref::LookForUpdates | Pref::EarlyVersions) => self.updates.looks_online(),
            f => self.rest.built(f),
        }
    }
    fn setting(&self, page: usize) -> Str<32> {
        const SECURITY: usize = 5;
        const STORAGE: usize = 6;
        const VPN: usize = 13;
        let known = self.rest.setting(page);
        match page {
            VPN => hand_apps::services::Vpn::vpn(self).map_or(self.words.not_set, |v| self.words.vpn_ways[v.way as usize]).into(),
            SECURITY if known.is_empty() => self.info(Info::Lock).as_str().into(),
            STORAGE if known.is_empty() => {
                let (w, kb) = (self.words, |n: u32| size(u64::from(n) * 1000));
                match self.folder.space() {
                    Some(s) => hand_ui::text!("{} {} {}", kb(s.free), w.free_of[0], kb(s.all)),
                    None if self.folder.has_card() => Str::new(),
                    None => w.free_of[1].into(),
                }
            }
            _ => known,
        }
    }
    fn has(&self, p: Part) -> bool {
        match p {
            Part::Card => self.folder.has_card(),
            p => self.rest.has(p),
        }
    }
    fn is_chosen(&self, f: Flag) -> bool {
        self.rest.is_chosen(f)
    }
    fn set_flag(&mut self, f: Flag, on: bool) {
        self.rest.set_flag(f, on);
        self.setting_changed();
    }
    fn set_level(&mut self, l: Level, v: i32) {
        self.rest.set_level(l, v);
        if l == Level::Volume {
            self.set_volume();
        }
        self.setting_changed();
    }
});
forward!(rest: Power {
    = fn battery(&self) -> Battery {
        let b = self.rest.battery();
        if self.drain_flash.is_none() {
            return b;
        }
        let (hours_left, measured) = self.drain.estimate(self.ms, &b).unwrap_or_default();
        Battery { hours_left, measured, ..b }
    }
    fn holding(&self, l: Load) -> Option<Holding> {
        let mut h = self.rest.holding(l)?;
        // What is invented is so to the end.
        if self.drain_flash.is_none() {
            return Some(h);
        }
        let w = self.words;
        match l {
            Load::Processor if !h.on => h.add(w.sleeps_after),
            Load::Processor | Load::Cellular | Load::Bluetooth => {}
            Load::Wifi if h.on => {
                if self.map.downloads.works() {
                    h.add(w.for_download);
                }
                if !matches!(Console::link(self), Link::Closed(_)) {
                    h.add(w.for_terminal);
                }
                if matches!(self.post().way, PostWay::Open) {
                    h.add(w.for_messages);
                }
                if hand_apps::services::Vpn::vpn(self).is_some_and(|v| v.on) {
                    h.add(w.vpn);
                }
            }
            Load::Mesh if h.on => h.add(w.for_messages),
            Load::Gps if h.on && self.trip().is_some_and(|t| !t.paused) => h.add(w.card_for[Held::Track as usize]),
            Load::Sound | Load::Card => {
                if let Some(held) = self.card_held().filter(|_| l == Load::Card) {
                    h.add(w.card_for.get(held as usize).copied().unwrap_or_default());
                }
                if Player::track(self).is_some_and(|t| !t.paused) {
                    h.add(w.music);
                }
                h.on = !h.by.is_empty();
            }
            _ => {}
        }
        if h.by.is_empty() {
            h.add(if h.on { w.for_nobody } else { w.at_rest });
        }
        Some(h)
    }
    fn hour(&self, ago: usize) -> Option<Hour> {
        if self.drain_flash.is_some() { self.drain.hour(ago) } else { self.rest.hour(ago) }
    }
    fn note_use(&mut self) {
        self.drain.note_use();
    }
});
forward!(rest: Radios {
    = fn radio(&self, r: Radio) -> RadioState {
        let mut state = self.rest.radio(r);
        if r == Radio::Wifi && self.nets.is_open() && state.on == Some(true) {
            state.detail = self.nets.detail(self.words);
            if self.vpn.is_down() {
                state.detail = text!("{}, {}", state.detail, self.words.vpn_beside);
            }
        }
        if r == Radio::Bluetooth && self.keyboards.is_open() && state.on == Some(true) {
            state.detail = self.keyboards.detail(self.words);
        }
        #[cfg(feature = "cellular")]
        if r == Radio::Cellular && state.on == Some(true) {
            state.detail = self.cell.detail(self.words);
        }
        state
    }
    fn set_radio(&mut self, r: Radio, on: bool) {
        self.rest.set_radio(r, on);
        self.setting_changed();
    }
    fn networks(&self) -> usize {
        if self.nets.is_open() { self.nets.networks() } else { self.rest.networks() }
    }
    fn network(&self, i: usize) -> Option<Network> {
        if self.nets.is_open() { self.nets.network(i, self.words) } else { self.rest.network(i) }
    }
    fn networks_known(&self) -> bool {
        self.nets.is_open() && self.nets.are_known()
    }
    fn join(&mut self, i: usize, password: &str) {
        if !self.nets.is_open() {
            return self.rest.join(i, password);
        }
        let (sealer, mut dice) = self.keeper.wifi();
        self.nets.join(i, password, sealer, &mut dice);
    }
    fn forget(&mut self, i: usize) {
        if self.nets.is_open() { self.nets.forget(i) } else { self.rest.forget(i) }
    }
    fn test_network(&mut self) {
        self.nets.test();
    }
    fn wifi_address(&self) -> Str<17> {
        self.nets.address()
    }
    fn keyboards(&self) -> usize {
        self.keyboards.count()
    }
    fn keyboard(&self, i: usize) -> Option<Keyboard> {
        self.keyboards.keyboard(i, self.words)
    }
    fn keyboard_search(&self) -> Search {
        self.keyboards.search()
    }
    fn look_for_keyboards(&mut self) {
        self.keyboards.look();
    }
    fn pair_keyboard(&mut self, id: u64) {
        self.keyboards.pair(id);
    }
    fn keyboard_step(&self) -> Option<(Str<32>, KeyboardStep)> {
        self.keyboards.pairing(self.words)
    }
    fn trust_keyboard(&mut self) {
        self.keyboards.agree();
    }
    fn end_keyboard_step(&mut self) {
        self.keyboards.end_pairing();
    }
    fn forget_keyboard(&mut self, id: u64) {
        self.keyboards.forget(id);
    }
});
// With `cellular` this is in `cell`.
#[cfg(not(feature = "cellular"))]
forward!(rest: Phone {
    &call() -> Option<Call>;
    dial(number: &str);
    hang_up();
    set_call(muted: bool, speaker: bool);
    tone(key: char);
    &past_calls() -> usize;
    &past_call(i: usize) -> Option<PastCall>;
    = fn whose(&self, number: &str) -> Str<48> {
        self.organiser.whose(number).map_or_else(|| self.rest.whose(number), |w| w.1)
    }
});
forward!(rest: Settings {
    &pref(p: Pref) -> i32;
    set_clock(t: DateTime);
    &other_time() -> Option<DateTime>;
    choose_time(other: bool);
    &mesh_name() -> Str<32>;
    &part(i: usize) -> Option<PartRow>;
    &crash() -> Option<Crash>;
    = fn card_space(&self) -> Option<Space> {
        self.folder.space()
    }
    fn update_state(&self) -> UpdateState {
        self.updates.state()
    }
    fn update_notes(&self) -> &str {
        self.updates.notes()
    }
    fn old_version(&self) -> Option<OldVersion> {
        self.updates.old_version()
    }
    fn card_use(&self) -> CardUse {
        let is_open = || self.music.track().is_some_and(|t| !t.paused) || self.reader.is_reading();
        self.care.state().unwrap_or_else(|| match self.card_held() {
            Some(why) => CardUse::Held(self.words.eject_held[why as usize]),
            None if is_open() => CardUse::Open,
            None => CardUse::Rest,
        })
    }
    fn lent(&self) -> Lent {
        self.lend.state()
    }
    fn request(&mut self, r: Request) {
        match r {
            Request::SaveCrash if self.rest.crash().is_some() => self.care.save(Report::Crash),
            Request::SaveCrash => {}
            Request::SaveTest => self.care.save(Report::Test),
            Request::EjectCard => self.leave_card(Goal::Eject),
            Request::FormatCard => self.leave_card(Goal::Format),
            Request::CardToUsb if lend::BUILT => self.leave_card(Goal::Lend),
            Request::CardFromUsb => self.lend.end(Back::Asked),
            Request::LookForUpdate => self.updates.look(),
            Request::InstallUpdate(build) => self.install_update(Some(build)),
            Request::GoBack => self.install_update(None),
            Request::LoadUpdate => self.updates.load(),
            Request::StopUpdate => self.updates.stop(),
            r => self.rest.request(r),
        }
    }
    fn used(&self, _: usize) -> Option<u32> {
        None
    }
    fn set_mesh_name(&mut self, name: &str) {
        self.rest.set_mesh_name(name);
        self.talk.set_name(name);
        self.setting_changed();
    }
    fn set_pref(&mut self, p: Pref, v: i32) {
        // Too late after so many: the right code sets the count to zero.
        if p == Pref::EraseVault && v != 0 && self.keeper.is_spent() {
            return;
        }
        self.rest.set_pref(p, v);
        self.setting_changed();
        if p == Pref::RowSize {
            self.reader.set_large(v != 0);
        }
        if p == Pref::Zone && self.dated {
            self.set_time(self.organiser.utc().into(), Zone::Floating, self.ms);
        }
    }
    fn info(&self, i: Info) -> Str<48> {
        match i {
            Info::Lock => match self.keeper.lock_style() {
                LockStyle::Pin => self.words.lock_kinds[0].0.into(),
                LockStyle::Phrase => self.words.lock_kinds[1].0.into(),
                LockStyle::Off => self.words.lock_off.into(),
            },
            i => self.rest.info(i),
        }
    }
    fn inner_space(&self) -> Space {
        let (free, all) = self.organiser.space();
        Space { free, all }
    }
});
forward!(keeper: Vault {
    &lock_style() -> LockStyle;
    &check() -> Check;
    end_check();
    &tries() -> Tries;
    &has_recovery() -> bool;
    &recovery() -> Str<34>;
    forget_recovery();
    confirm_recovery() -> bool;
    &secrets(tab: usize) -> usize;
    secret_draft(what: Piece) -> Option<&mut dyn TextBuf>;
    make_password(r: &Recipe) -> Str<108>;
    = fn try_code(&mut self, l: Lock, code: &str) {
        // The screens do not ask then; this is for the one that forgets it.
        if !self.stranger_runs() {
            self.keeper.try_code(l, code);
            self.hurry_wake();
        }
    }
    fn erased(&self) -> Option<Erased> {
        let may_know = self.keeper.is_open(Lock::Device) && !self.keeper.is_spent();
        let l = self.loss.filter(|l| l.done && may_know)?;
        let at = (l.at != 0).then(|| {
            let minutes = self.local(l.at.into()).div_euclid(60);
            DateTime::at(Moment { day: minutes.div_euclid(1440) as i32, minute: minutes.rem_euclid(1440) as u16 })
        });
        Some(Erased { at, secrets: l.secrets, private: l.private, paired: l.paired })
    }
    fn confirm_erased(&mut self) {
        self.loss = None;
        if self.kept.settings.set_erased(None).is_err() {
            self.kept.failed = true;
        }
    }
    fn set_code(&mut self, old: &str, style: LockStyle, new: &str, recovery: bool) {
        if !self.stranger_runs() {
            self.keeper.set_code(old, style, new, recovery);
            self.hurry_wake();
        }
    }
    fn hold_code(&mut self, code: &str) {
        self.keeper.hold_code(code);
    }
    fn holds_code(&self) -> bool {
        self.keeper.holds_code()
    }
    fn make_recovery(&mut self, code: &str) {
        if !self.stranger_runs() {
            self.keeper.make_recovery(code);
            self.hurry_wake();
        }
    }
    fn recover(&mut self, written: &str, style: LockStyle, new: &str) {
        if !self.stranger_runs() {
            self.keeper.recover(written, style, new);
            self.hurry_wake();
        }
    }
    fn is_open(&self, l: Lock) -> bool {
        self.keeper.is_open(l) && (l != Lock::Notes || !self.organiser.is_locked())
    }
    fn close(&mut self, l: Lock) {
        self.keeper.close(l);
        self.console.has_to_stop |= l == Lock::Device;
        if l == Lock::Device {
            self.lend.end(Back::Locked);
        }
        // Also if there is no code, so that nothing else is locked by it.
        if l == Lock::Device
            && let Some(shared) = self.organiser.shared()
        {
            shared.lock();
        }
        if l != Lock::Device && !self.keeper.is_open(l) {
            self.organiser.lock();
        }
        self.tell_sync();
    }
    fn secret(&self, tab: usize, i: usize) -> Option<Secret> {
        self.keeper.secret(tab, i).map(|s| self.with_use(s))
    }
    fn secret_by_id(&self, id: u32) -> Option<Secret> {
        self.keeper.secret_by_id(id).map(|s| self.with_use(s))
    }
    fn code(&self, id: u32) -> Option<Code> {
        self.keeper.code(&self.organiser, id)
    }
    fn reveal(&self, id: u32, what: Piece, out: &mut dyn fmt::Write) {
        self.keeper.reveal(&self.organiser, id, what, out);
    }
    fn edit_secret(&mut self, id: u32, kind: SecretKind, again: bool) {
        self.keeper.edit_secret(&self.organiser, id, kind, again);
    }
    fn keep_draft(&mut self, as_it_is: bool) -> Result<u32, NotKept> {
        self.keeper.keep_draft(&mut self.organiser, as_it_is)
    }
    fn drop_draft(&mut self) {
        self.keeper.drop_draft(&mut self.organiser);
    }
    fn trash_secret(&mut self, id: u32) {
        self.keeper.trash_secret(&mut self.organiser, id);
    }
    fn restore_secret(&mut self, id: u32) {
        self.keeper.restore_secret(&mut self.organiser, id);
    }
    fn strength(&self, r: &Recipe) -> u32 {
        strength(r)
    }
    fn make_key(&mut self, name: &str) -> Option<u32> {
        self.keeper.make_key(&mut self.organiser, name)
    }
});
impl<F: NorFlash, R: Rest> Computers for Joined<'_, F, R> {
    fn has_sync(&self) -> bool {
        self.organiser.shared().is_some()
    }
    fn computer(&self, i: usize) -> Option<Computer> {
        self.organiser.partner(i)
    }
    fn remove_computer(&mut self, id: &[u8; 16]) -> bool {
        if let Some(shared) = self.organiser.shared() {
            shared.stop_files(Some(id));
        }
        self.organiser.remove_partner(id)
    }
    fn show_pairing(&mut self, on: bool) {
        if let Some(shared) = self.organiser.shared() {
            shared.show_pairing(on, self.organiser.random());
        }
    }
    fn pairing(&self) -> Pairing {
        self.organiser.shared().map(Shared::pairing).unwrap_or_default()
    }
    fn new_code(&mut self) {
        if let Some(shared) = self.organiser.shared() {
            shared.new_code(self.organiser.random());
        }
    }
    fn syncing(&self) -> Option<ComputerName> {
        self.organiser.shared()?.guest()
    }
    fn receiving(&self) -> Option<Receiving> {
        self.organiser.shared()?.receiving()
    }
    fn stop_files(&mut self) {
        if let Some(shared) = self.organiser.shared() {
            shared.stop_files(None);
        }
    }
    fn asked(&self) -> Option<Asked> {
        self.organiser.shared()?.asked()
    }
    fn answer_computer(&mut self, number: u32, yes: bool, private: bool) {
        if let Some(shared) = self.organiser.shared() {
            shared.answer(number, yes, private);
        }
    }
    fn sync_news(&mut self) -> Option<SyncNews> {
        self.organiser.shared()?.take_told()
    }
}
forward!(rest: Clocks {
    &city(i: usize) -> Option<City>;
    = fn add_city(&mut self, zone: i32) -> bool {
        self.setting_changed();
        self.rest.add_city(zone)
    }
    fn swap_cities(&mut self, a: usize, b: usize) {
        self.rest.swap_cities(a, b);
        self.setting_changed();
    }
    fn trash_city(&mut self, i: usize) {
        self.rest.trash_city(i);
        self.setting_changed();
    }
    fn restore_city(&mut self) {
        self.rest.restore_city();
        self.setting_changed();
    }
    fn wake(&self, i: usize) -> Option<Wake> {
        self.wake_shown(i)
    }
    fn set_wake(&mut self, i: usize, w: &Wake) {
        self.change_wake(i, w);
    }
    fn add_wake(&mut self, w: &Wake) -> Option<u32> {
        self.make_wake(w)
    }
    fn trash_wake(&mut self, i: usize) {
        self.throw_wake(i);
    }
    fn restore_wake(&mut self) {
        self.unthrow_wake();
    }
    fn rings_at(&self, i: usize) -> Option<Moment> {
        self.wake_rings(i)
    }
    fn timer(&self) -> Timer {
        self.clocks.timer()
    }
    fn start_timer(&mut self, seconds: u32) {
        self.clocks.start_timer(seconds);
        self.setting_changed();
    }
    fn pause_timer(&mut self, pause: bool) {
        self.clocks.pause_timer(pause);
        self.setting_changed();
    }
    fn stopwatch(&self) -> Stopwatch {
        self.clocks.stopwatch()
    }
    fn lap(&self, i: usize) -> (u32, u32) {
        self.clocks.lap(i)
    }
    fn run_stopwatch(&mut self, run: bool) {
        self.clocks.run_stopwatch(run);
    }
    fn add_lap(&mut self) {
        self.clocks.add_lap();
    }
    fn reset_stopwatch(&mut self) {
        self.clocks.reset_stopwatch();
    }
});
forward!(folder: Files {
    look_in_folder();
    &folder_state() -> FolderState;
    &folder_opened() -> (u32, usize);
    &more_files() -> bool;
    &folder() -> Str<96>;
    &on_card() -> bool;
    use_card(card: bool);
    &files() -> usize;
    &file(i: usize) -> Option<FileRow>;
    enter_folder(i: usize);
    leave_folder() -> bool;
    restore_file(id: u32) -> bool;
    card_fault() -> Option<CardFault>;
    &is_deleting() -> bool;
    delete_for_good() -> bool;
    &carried() -> Option<Carried>;
    &fits_here() -> bool;
    put_down() -> bool;
    let_go();
    make_folder(name: &str) -> Result<(), NameFault>;
    = fn pick_up(&mut self, i: usize, copy: bool) -> bool {
        !self.is_being_written(i) && self.folder.pick_up(i, copy)
    }
    fn rename_file(&mut self, i: usize, name: &str) -> Result<(), NameFault> {
        if self.is_being_written(i) {
            return Err(NameFault::Busy);
        }
        self.folder.rename_file(i, name)
    }
    fn trash_file(&mut self, i: usize) -> Option<u32> {
        if self.is_being_written(i) { None } else { self.folder.trash_file(i) }
    }
});
impl<F: NorFlash, R: Rest> Joined<'_, F, R> {
    /// The folder that a recording is being written into, and what is in it; and what there is of a map that is not
    /// complete, with its folder.
    fn is_being_written(&self, i: usize) -> bool {
        let folder = self.folder.folder();
        let name = self.folder.file(i).map(|f| f.name).unwrap_or_default();
        let at = if folder.is_empty() { name.as_str() } else { &folder };
        let is = |own: &str| at.eq_ignore_ascii_case(own.trim_start_matches('/'));
        (self.dictaphone.recording().is_some() && is(hand_recorder::name::FOLDER))
            || (is(fetch::FOLDER) && self.map.downloads.needs((!folder.is_empty()).then_some(&name)))
    }
}
impl<F: NorFlash, R: Rest> Bench for Joined<'_, F, R> {
    fn finding(&self, t: Test) -> Option<Finding> {
        if t != Test::Card {
            return self.rest.finding(t);
        }
        Some(match self.folder.proof() {
            None => Finding::default(),
            Some(Ok(kb)) => Finding { works: Some(true), seen: text!("{kb} {}", self.words.card_proved) },
            // A full card may be a good one.
            Some(Err(e)) => {
                let works = (e != Trouble::Full).then_some(false);
                Finding { works, seen: self.words.card_troubles[e as usize].into() }
            }
        })
    }
    fn run_test(&mut self, t: Option<Test>) {
        self.testing = t;
        if t == Some(Test::Card) {
            self.folder.prove();
        }
        self.rest.run_test(t);
    }
    fn tested(&self) -> Tested {
        self.rest.tested()
    }
    fn set_tested(&mut self, t: Tested) {
        self.rest.set_tested(t);
        self.setting_changed();
    }
}
forward!(rest: Sensors {
    &reading(s: Sense) -> [Option<i32>; 3];
    &chart(s: Sense, k: usize, out: &mut [i8; CHART]) -> bool;
    hold_sensors(on: bool);
    &sensors_held() -> bool;
});
forward!(rest: Tape {
    &calc() -> CalcState;
    &calc_line(page: u8) -> Str<64>;
    &tape(back: usize) -> Option<(Str<64>, f64)>;
    = fn set_calc(&mut self, c: CalcState) {
        self.rest.set_calc(c);
        self.setting_changed();
    }
    fn set_calc_line(&mut self, page: u8, line: &str) {
        self.rest.set_calc_line(page, line);
        self.setting_changed();
    }
    fn add_tape(&mut self, what: &str, result: f64) {
        self.rest.add_tape(what, result);
        self.setting_changed();
    }
    fn clear_tape(&mut self) {
        self.rest.clear_tape();
        self.setting_changed();
    }
    fn restore_tape(&mut self) {
        self.rest.restore_tape();
        self.setting_changed();
    }
});
forward!(music: Player {
    &track() -> Option<Track>;
    player_key(k: PlayerKey);
    &queued(i: usize) -> Option<Str<64>>;
    play_queued(i: usize);
    &shuffled() -> bool;
    set_shuffle(on: bool);
    &speed() -> u16;
    set_speed(percent: u16);
    &collection() -> Collection;
    find_music(on: bool);
    &shelf(s: Shelf) -> Option<usize>;
    &shelf_row(s: Shelf, i: usize) -> Option<ShelfRow>;
    &shelf_name(s: Shelf) -> Str<64>;
    play_shelf(s: Shelf, i: usize, shuffle: bool);
    pick_song(from: Option<(Shelf, usize)>);
    add_to_playlist(i: Option<usize>);
    &lyrics() -> Lyrics;
    &lyric(i: usize) -> Option<(u32, Str<128>)>;
    turn_lyrics(from: u32);
    music_trouble() -> Option<(MusicFault, Str<48>)>;
    = fn play_file(&mut self, i: usize) -> bool {
        let Some(row) = self.folder.file(i).filter(|r| !r.folder) else { return false };
        let place = self.folder.place(i);
        place.is_some_and(|(folder, index)| self.music.play_entry(folder, index, &row.name, false))
    }
});
impl<F: NorFlash, R: Rest> Games for Joined<'_, F, R> {
    fn games(&self) -> &hand_games::Shelf {
        self.games.shelf
    }
    fn games_mut(&mut self) -> &mut hand_games::Shelf {
        self.games.shelf
    }
}

forward!(dictaphone: Recorder {
    look_for_takes();
    &recording() -> Option<Recording>;
    &mark(i: usize) -> Option<(u32, Str<48>)>;
    stop_recording();
    pause_recording(pause: bool);
    add_mark();
    &takes() -> usize;
    &take(i: usize) -> Option<Take>;
    = fn play_take(&mut self, i: usize) -> bool {
        let place = self.dictaphone.place(i);
        place.is_some_and(|(folder, index, name)| self.music.play_entry(folder, index, &name, true))
    }
    fn play_recording(&mut self, file: &str) -> bool {
        self.music.play_path(&text!("{}/{file}", hand_recorder::name::FOLDER) as &Str<96>, true)
    }
    fn record(&mut self) {
        // It would be heard in the recording, which also takes its memory. Its place is kept.
        if self.music.track().is_some_and(|t| !t.paused) {
            self.music.pause();
        }
        self.dictaphone.set_choice(self.rest.pref(Pref::Recordings));
        self.dictaphone.record();
    }
    fn hours_left(&self) -> Option<u32> {
        let rate = params(self.rest.pref(Pref::Recordings)).bytes_per_second();
        self.folder.space().map(|s| (u64::from(s.free) * 1000 / u64::from(rate) / 3600) as u32)
    }
    fn trash_take(&mut self, i: usize) -> Option<u32> {
        let (folder, index, name) = self.dictaphone.place(i)?;
        let id = self.folder.trash_in(folder, index, &name)?;
        self.dictaphone.take_out(i);
        Some(id)
    }
});
forward!(reader: Books {
    &book_list() -> Listing;
    licence(part: usize, f: &mut dyn FnMut(&str)) -> bool;
    &books_by_title() -> bool;
    &books() -> usize;
    &book(i: usize) -> Option<Book>;
    open_book(key: u32);
    find_in_book(words: &str);
    &hunt() -> Hunt;
    reopen_book_file();
    &book_title() -> Str<64>;
    close_book();
    stay_in_book();
    &book_state() -> BookState;
    &chapters() -> usize;
    &chapter(i: usize) -> Option<(Str<48>, u8)>;
    go_to_chapter(i: usize);
    &bookmark(i: usize) -> Option<(Str<32>, u8)>;
    add_bookmark() -> bool;
    drop_bookmark(i: usize);
    restore_bookmark() -> bool;
    go_to_bookmark(i: usize);
    &book_place() -> BookPlace;
    &book_line(i: usize) -> Option<BookLine>;
    &book_faces() -> &Faces;
    turn(by: i32) -> bool;
    = fn sort_books(&mut self, by_title: bool) {
        self.rest.set_pref(Pref::BooksByTitle, by_title.into());
        self.setting_changed();
        self.reader.sort_books(by_title);
    }
    fn open_book_file(&mut self, i: usize) -> bool {
        let Some(row) = self.folder.file(i).filter(|r| !r.folder) else { return false };
        let Some((folder, index)) = self.folder.place(i) else { return false };
        self.reader.open_file(folder, index, &row.name, false);
        true
    }
    fn open_as_text(&mut self, i: usize) -> bool {
        let Some(row) = self.folder.file(i).filter(|r| !r.folder) else { return false };
        let Some((folder, index)) = self.folder.place(i) else { return false };
        self.reader.open_file(folder, index, &row.name, true);
        true
    }
    fn find_books(&mut self, whole_card: Option<bool>) {
        if let Some(w) = whole_card {
            self.rest.set_pref(Pref::BooksAnywhere, w.into());
            self.setting_changed();
        }
        self.reader.find_books(whole_card);
    }
});
forward!(gallery: Pictures {
    look_for_pictures();
    &picture_list() -> Listing;
    &asked_picture() -> Option<usize>;
    &pictures() -> usize;
    &picture(i: usize) -> Option<Picture>;
    &thumb_row(i: usize, y: i32) -> [u32; 3];
    &picture_shown(i: usize) -> Option<bool>;
    &picture_size(i: usize) -> Option<(u32, u32)>;
    &look_at_picture(i: usize, look: Look) -> bool;
    &picture_row(i: usize, look: Look, y: i32) -> [u32; 8];
    &mail_picture(i: usize, turn: u8) -> Option<(i32, i32)>;
    &mail_picture_row(y: i32) -> [u32; 6];
    &letter_picture(number: u32) -> Option<bool>;
    &letter_picture_row(y: i32) -> [u32; 8];
    = fn set_lock_picture(&mut self, i: usize, look: Look) -> bool {
        let above = (PICTURE.1 - LOCK_PICTURE.1) / 2;
        let Self { gallery, wall, .. } = self;
        gallery.look_at_picture(i, look)
            && gallery.picture_shown(i) == Some(true)
            && wall.set(|y| gallery.picture_row(i, look, y + above))
    }
    fn has_lock_picture(&self) -> bool {
        self.wall.is_there()
    }
    fn lock_picture_row(&self, y: i32) -> [u32; 8] {
        self.wall.row(y)
    }
    fn drop_lock_picture(&mut self) {
        self.wall.clear();
    }
    fn picture_of_file(&mut self, i: usize) {
        if let Some((folder, index)) = self.folder.place(i) {
            self.gallery.show_folder(folder, index);
        }
    }
    fn trash_picture(&mut self, i: usize) -> Option<u32> {
        let (folder, index, name) = self.gallery.take_out(i)?;
        let id = self.folder.trash_in(folder, index, name);
        if id.is_none() {
            self.gallery.look_again();
        }
        id
    }
});
forward!(map: Maps {
    &draw_map(v: &MapView, put: &mut dyn FnMut(i32, i32, &[u32; MAP_WORDS]));
    &map_place() -> (World, u8);
    set_map_place(at: World, zoom: u8);
    &map_credit() -> Str<64>;
    &map_trouble() -> &'static str;
    &fix() -> Option<Fix>;
    &satellite(i: usize) -> Option<Satellite>;
    restart_gps();
    &pin(i: usize) -> Option<Pin>;
    &place(id: u32) -> Option<Pin>;
    &area(i: usize) -> Option<MapArea>;
    &area_place(i: usize) -> Option<(World, u8)>;
    &named_from(id: u32) -> Option<u8>;
    &map_edges() -> Option<(World, World)>;
    update_area(i: usize) -> bool;
    delete_area(i: usize);
    &map_server() -> MapServer;
    set_map_server(address: &str) -> Result<(), &'static str>;
    &map_source(i: usize) -> Option<MapSource>;
    &plan_area(w: &AreaWish) -> AreaPlan;
    fetch_area(w: &AreaWish);
    &trip() -> Option<Trip>;
    &trip_point(i: usize) -> Option<World>;
    &my_place(i: usize) -> Option<Pin>;
    keep_place(i: Option<usize>, p: &Pin) -> Result<(), PlaceFault>;
    trash_place(i: usize) -> bool;
    restore_place() -> bool;
    look_for_tracks();
    &track_list() -> Listing;
    &track_file(i: usize) -> Option<TrackFile>;
    &track_saving() -> Saving;
    open_track(i: usize);
    &track_shown() -> Option<TrackShown>;
    &shown_point(i: usize) -> Option<World>;
    &shown_place(i: usize) -> Option<Pin>;
    = fn trip_key(&mut self, k: TripKey) {
        if k == TripKey::Start && self.map.trip().is_none() {
            // Its file is named after the time.
            self.map.walks.begun = self.rest.knows_time().then(|| self.rest.now().moment());
        }
        self.map.trip_key(k);
    }
    fn open_track_file(&mut self, i: usize) -> bool {
        let Some(row) = self.folder.file(i).filter(|r| !r.folder) else { return false };
        let Some((folder, index)) = self.folder.place(i) else { return false };
        self.map.walks.show_file(folder, index, &row.name)
    }
    fn trash_track(&mut self, i: usize) -> Option<u32> {
        let (folder, index, name) = self.map.walks.place(i)?;
        let id = self.folder.trash_in(folder, index, &name)?;
        self.map.walks.drop_track(i);
        Some(id)
    }
});
