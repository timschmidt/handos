//! The half that goes along with the card.
//!
//! It is one state machine cut into steps. A step does the most urgent thing
//! there is, and none takes the card for longer than one read of
//! [`CHUNK`] bytes or a handful of single sectors: whoever owns the card can
//! give it to somebody else after each. The order is
//!
//! 1. what was pressed, and what the sound has reached meanwhile;
//! 2. bytes for the decoder, while less than half of them are left;
//! 3. the file that follows, so that its beginning is there in time;
//! 4. names and rows for the screens, a new queue;
//! 5. bytes until the ring is full;
//! 6. the place in the song and the queue, for the next start;
//! 7. going over the card for the library.
//!
//! Which song comes next and what a key means is not decided here but by
//! [`hand_player::Player`]. It lives in the time that is *heard*: a song that
//! is decoded ahead becomes the present one for it when its first sample goes
//! out.

use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_fs::{BlockDevice, DirEntry, Error, File, Locator, Volume};
use hand_index::card::Handles;
use hand_library::card::TagState;
use hand_library::{FindStep, Library, Suspended};
use hand_player::queue::{Edit, Item, edit};
use hand_player::{Action, Actions, Command, Config, Event, Player, State, TrackRef, image, name_hash};
use hand_stream::ByteSource;
use hand_stream::ring::Target;
use hand_ui::Str;

use crate::adding::{Adding, Picked};
use crate::engine::Tape;
use crate::front::{Front, Press, Shown, Trouble};
use crate::keep::{Keep, Load};
use crate::lists::Fill;
use crate::loan::Turn;
use crate::sound::{Order, What};
use crate::words::Search;
use crate::{Complaint, Deck, QUEUE, Scan};

/// Bytes of one read: long enough that the card works at a good speed, short
/// enough to give it away again after 2 to 8 ms.
pub(crate) const CHUNK: usize = 8 * 1024;
/// Working memory for the library's tables.
const SCRATCH: usize = 20 * 1024;
/// So often a read is tried before the rest of the file is given up.
const TRIES: u8 = 3;

pub(crate) type Failure<D> = Error<<D as BlockDevice>::Error>;

/// Memory for the [`Reader`], for PSRAM: 92 KB.
pub struct Shelf {
    /// The queue, and the one that is being put together.
    pub(crate) queues: [[Item; QUEUE]; 2],
    pub(crate) chunk: [u8; CHUNK],
    pub(crate) scratch: [u8; SCRATCH],
}

impl Shelf {
    #[must_use]
    pub const fn new() -> Self {
        Self { queues: [[Item::EMPTY; QUEUE]; 2], chunk: [0; CHUNK], scratch: [0; SCRATCH] }
    }
}

impl Default for Shelf {
    fn default() -> Self {
        Self::new()
    }
}

/// What a step came to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Did {
    /// There is more to do at once; otherwise wait for
    /// [`Reader::wanted`], a tenth of a second at most.
    pub more: bool,
    /// The screens have something new to show.
    pub changed: bool,
    /// The decoder will run out of bytes soon: before anybody else gets the
    /// card for long, step again.
    pub urgent: bool,
}

/// A song with its file.
#[derive(Clone, Debug)]
pub(crate) struct Song {
    pub id: u32,
    /// Its place in the queue before any shuffling; [`u32::MAX`] if it is not
    /// from there.
    item: u32,
    pub track: TrackRef,
    pub file: File,
    /// The name without its ending, and the ending.
    pub name: Str<64>,
    pub kind: Str<8>,
    failed: u8,
}

/// See the [module's](self) description.
pub struct Reader<'d, M: RawMutex> {
    pub(crate) deck: &'d Deck<'d, M>,
    pub(crate) shelf: &'d mut Shelf,
    pub(crate) player: Player,
    pub(crate) keep: Keep,
    /// Which of the two queues is played, how long it is, and its identity.
    pub(crate) side: usize,
    pub(crate) len: usize,
    pub(crate) queue: u32,
    pub(crate) serial: u32,
    ids: u32,
    pub(crate) now: Option<Song>,
    /// The song behind it, and which one the player wants there.
    ahead: Option<Song>,
    want_ahead: Option<u32>,
    /// The player was told that the present file is read; or the file that
    /// follows cannot be opened.
    asked: bool,
    lost: bool,
    /// The song whose names were looked up.
    pub(crate) named: u32,
    /// The song that is being looked up in the library.
    pub(crate) search: Option<(Locator, FindStep)>,
    /// Going over the card is done, but for closing its files.
    pub(crate) ending: bool,
    pub(crate) fill: Option<Fill>,
    pub(crate) entry: DirEntry,
    pub(crate) library: Option<Library>,
    pub(crate) handles: Handles,
    pub(crate) scan: Option<Suspended>,
    pub(crate) scan_handles: Handles,
    pub(crate) scan_tags: TagState,
    pub(crate) scanned: bool,
    /// For what is left to chance.
    pub(crate) chance: u32,
    pub(crate) lists: crate::lists::Lists,
    /// The song for a playlist, and on its way there.
    pub(crate) picked: Option<Picked>,
    pub(crate) adding: Option<Adding>,
    /// Where the words of the song are.
    pub(crate) search_words: Search,
    /// What the rows of the queue on the screen were made for.
    rows_of: (u32, Option<hand_player::Shuffle>),
    there: bool,
    ms: Option<u32>,
    /// Where the song goes on when the memory comes back.
    rested: Option<u64>,
}

impl<'d, M: RawMutex> Reader<'d, M> {
    pub(crate) fn new(deck: &'d Deck<'d, M>, shelf: &'d mut Shelf) -> Self {
        let mut keep = Keep::new(Load::Done);
        Self {
            deck,
            shelf,
            player: Player::new(Config::default(), &mut keep.image.load(&[])),
            keep,
            side: 0,
            len: 0,
            queue: 0,
            serial: 0,
            ids: 0,
            now: None,
            ahead: None,
            want_ahead: None,
            asked: false,
            lost: false,
            named: 0,
            search: None,
            ending: false,
            fill: None,
            entry: DirEntry::new(),
            library: None,
            handles: Handles::new(),
            scan: None,
            scan_handles: Handles::new(),
            scan_tags: TagState::new(),
            scanned: false,
            chance: 0,
            lists: crate::lists::Lists::new(),
            picked: None,
            adding: None,
            search_words: Search::new(),
            rows_of: (0, None),
            there: false,
            ms: None,
            rested: None,
        }
    }

    /// There is a card now, perhaps another one; or there is none. The rows of
    /// the last one are gone, and what played is silent.
    pub fn set_card(&mut self, there: bool) {
        // The ring of bytes cannot be emptied from here; without an order the
        // decoder does not look at it.
        self.deck.sound.order(Order::Stop, false);
        self.deck.sound.set_play(false);
        self.keep = Keep::new(if there { Load::Player } else { Load::Done });
        self.player = Player::new(Config::default(), &mut self.keep.image.load(&[]));
        (self.now, self.ahead, self.want_ahead, self.fill) = (None, None, None, None);
        (self.len, self.queue, self.asked, self.lost, self.named) = (0, 0, false, false, 0);
        (self.library, self.search) = (None, None);
        (self.scan, self.scanned, self.ending) = (None, false, false);
        (self.handles, self.scan_handles, self.scan_tags) = (Handles::new(), Handles::new(), TagState::new());
        self.lists = crate::lists::Lists::new();
        (self.picked, self.adding, self.search_words) = (None, None, Search::new());
        (self.there, self.ms, self.rested) = (there, None, None);
        // Who looks at the library now, asks again.
        self.deck.with(|f| f.clear(there));
        self.deck.card_wake.signal(());
    }

    /// Ready when something wants a [`step`](Self::step).
    pub async fn wanted(&self) {
        self.deck.card_wake.wait().await;
    }

    /// Something plays, or tries to: call [`step`](Self::step) ten times a
    /// second. Without, only when [`wanted`](Self::wanted) says so.
    #[must_use]
    pub fn plays(&self) -> bool {
        self.deck.sound.is_open()
    }

    /// One piece of work. `now_ms` may wrap around.
    pub async fn step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, now_ms: u32) -> Did {
        let passed = self.ms.map_or(0, |ms| now_ms.wrapping_sub(ms).min(10_000));
        self.ms = Some(now_ms);
        if !self.there {
            self.share().await;
            return Did::default();
        }
        if self.keep.load != Load::Done {
            self.load(card).await;
            return Did { more: true, changed: self.keep.load == Load::Done, urgent: false };
        }
        let mut did = Did { changed: self.hear(card, passed).await, ..Did::default() };
        if let Some(p) = self.deck.with(Front::take_press) {
            self.chance = (self.chance ^ now_ms).wrapping_mul(0x9E37_79B1).rotate_left(13) ^ passed;
            self.player.stir(self.chance);
            self.press(card, p).await;
            self.show();
            return Did { more: true, changed: true, urgent: false };
        }
        if self.deck.turn(|t| matches!(t, Turn::Asked)) {
            self.tell(card, Event::Command(Command::Pause)).await;
            self.deck.sound.set_play(false);
            self.show();
            did.changed = true;
        }
        self.share().await;
        did.more = self.feed(card, true).await || self.follow(card).await;
        if !did.more
            && (self.name(card).await || self.fill(card).await || self.words(card).await || self.title(card).await)
        {
            (did.more, did.changed) = (true, true);
        }
        if !did.more && (self.rows(card).await || self.find_lists(card).await || self.add_step(card).await) {
            (did.more, did.changed) = (true, true);
        }
        did.more = did.more || self.feed(card, false).await || self.save(card).await;
        if !did.more && self.has_time().await && self.scan(card).await {
            did.more = true;
            did.changed |= !matches!(self.deck.with(|f| f.scan), Scan::Looking(n) if n % 16 != 0);
        }
        did.urgent = self.is_urgent().await;
        did
    }

    /// Gives the memory for bytes away if it is wanted, or takes it back: see
    /// [`Loan`](crate::Loan). [`step`](Self::step) does it too; without a card
    /// call this in its place.
    pub async fn share(&mut self) {
        if self.deck.turn(|t| matches!(t, Turn::Asked)) {
            let heard = self.deck.sound.heard();
            let Some(stream) = self.deck.stream.lock().await.take() else { return };
            if let (Some(now), Some(_)) = (&self.now, stream.now) {
                let heard = heard.filter(|h| h.0.song == now.id).map(|h| h.1);
                self.rested = heard.or(self.player.current().map(|c| c.frame));
            }
            self.ahead = None;
            self.deck.sound.order(Order::Stop, false);
            self.deck.turn(|t| {
                *t = match core::mem::replace(t, Turn::Player) {
                    Turn::Asked => Turn::Ready(stream),
                    // They have thought better of it.
                    _ => Turn::Back(stream),
                }
            });
            self.deck.lent.signal(());
        }
        let back = self.deck.turn(|t| match core::mem::replace(t, Turn::Player) {
            Turn::Back(s) => Some(s),
            other => {
                *t = other;
                None
            }
        });
        let Some(mut stream) = back else { return };
        stream.ring.lend();
        (stream.now, stream.next) = (None, None);
        *self.deck.stream.lock().await = Some(stream);
        if let Some(frame) = self.rested.take()
            && let Some(song) = self.now.take()
        {
            self.begin(song, frame).await;
        }
    }

    /// Writes down where the music is, before the power goes or the card is
    /// taken out. The sound may go on.
    pub async fn keep<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) {
        if !self.there || self.keep.load != Load::Done {
            return;
        }
        self.player.handle(Event::Shutdown, &mut self.keep.image, &mut Actions::default());
        while self.save(card).await {}
        self.pause_scan(card).await;
    }

    pub(crate) fn complain(&self, what: Complaint, name: &str) {
        self.deck.with(|f| f.trouble = Some(Trouble { what, name: name.into() }));
    }

    pub(crate) fn queue(&self) -> &[Item] {
        self.shelf.queues.get(self.side).and_then(|q| q.get(..self.len)).unwrap_or(&[])
    }

    // -------------------------------------------------------- the player

    /// Tells the player, and does what it answers.
    pub(crate) async fn tell<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, event: Event) {
        let mut next = Some(event);
        // Each round that fails counts for the player, which gives up in time.
        while let Some(event) = next.take() {
            let mut out = Actions::default();
            self.player.handle(event, &mut self.keep.image, &mut out);
            next = self.act(card, &out).await;
        }
    }

    pub(crate) async fn act<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, out: &Actions) -> Option<Event> {
        let mut failed = None;
        for a in out.iter() {
            match a {
                Action::Open { item, start_frame, gapless, paused } => {
                    self.want_ahead = None;
                    self.set_paused(paused);
                    if gapless && self.ahead.as_ref().is_some_and(|s| s.item == item) {
                        (self.now, self.asked, self.lost) = (self.ahead.take(), false, false);
                        continue;
                    }
                    let at = self.queue().get(item as usize).copied();
                    match self.open(card, at, item).await {
                        Ok(song) => self.begin(song, start_frame).await,
                        Err((c, name)) => {
                            self.complain(c, &name);
                            failed = Some(Event::OpenFailed);
                        }
                    }
                }
                Action::OpenTrack { track, start_frame, paused } => {
                    self.want_ahead = None;
                    self.set_paused(paused);
                    let at = (track.serial == self.serial).then(|| track.into());
                    match self.open(card, at, u32::MAX).await {
                        Ok(song) if song.track == track => self.begin(song, start_frame).await,
                        _ => failed = Some(Event::OpenFailed),
                    }
                }
                Action::Prefetch { item } => (self.want_ahead, self.lost) = (Some(item), false),
                Action::CancelPrefetch => {
                    (self.want_ahead, self.asked) = (None, false);
                    self.drop_ahead().await;
                }
                Action::Seek { frame } => {
                    if let Some(id) = self.now.as_ref().map(|s| s.id)
                        && !self.deck.sound.seek(id, frame)
                        && let Some(song) = self.now.take()
                    {
                        // It is decoded to its end, and the next one perhaps
                        // begun: from the file again.
                        self.begin(song, frame).await;
                    }
                }
                Action::Pause => self.set_paused(true),
                Action::Resume => self.set_paused(false),
                Action::Stop => {
                    self.set_paused(true);
                    self.want_ahead = None;
                    self.silence(Order::Stop).await;
                }
            }
        }
        failed
    }

    fn set_paused(&self, paused: bool) {
        // A key pressed since then has had its effect already.
        if self.deck.with(|f| f.no_presses()) {
            self.deck.sound.set_play(!paused);
        }
    }

    /// Opens the file of a queue item, if it is still the same one.
    async fn open<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        at: Option<Item>,
        item: u32,
    ) -> Result<Song, (Complaint, Str<64>)> {
        let at = at.ok_or((Complaint::Gone, Str::new()))?;
        let e = &mut self.entry;
        let why = |e: Failure<D>| match e {
            Error::NotFound | Error::Corrupt | Error::IsADirectory => Complaint::Gone,
            _ => Complaint::Card,
        };
        card.open_locator(at.locator(), e).await.map_err(|x| (why(x), Str::new()))?;
        if !at.fits(name_hash(e.name())) {
            return Err((Complaint::Gone, Str::new()));
        }
        let (name, kind) = e.name().rsplit_once('.').unwrap_or((e.name(), ""));
        let name: Str<64> = name.into();
        let mut lower = Str::<8>::new();
        kind.chars().for_each(|c| lower.push(c.to_ascii_lowercase()));
        if e.is_dir() {
            return Err((Complaint::Gone, name));
        }
        let file = card.open_entry(e).map_err(|x| (why(x), name))?;
        self.ids = self.ids.wrapping_add(1).max(1);
        let track = TrackRef::new(self.serial, at.locator(), e.name());
        Ok(Song { id: self.ids, item, track, file, name, kind: lower, failed: 0 })
    }

    /// Has a song played from `frame` on, now.
    async fn begin(&mut self, song: Song, frame: u64) {
        {
            let mut s = self.deck.stream.lock().await;
            if let Some(s) = &mut *s {
                s.ring.reset(Some(song.file.size()));
                (s.now, s.next) = (Some(Tape { song: song.id, kind: song.kind }), None);
                self.deck.sound.order(Order::Open(frame), frame > 0);
            } else {
                self.rested = Some(frame);
            }
        }
        (self.now, self.ahead, self.asked, self.lost) = (Some(song), None, false, false);
    }

    /// Empties the ring of bytes and orders what does not need them.
    async fn silence(&mut self, order: Order) {
        let mut s = self.deck.stream.lock().await;
        if let Some(s) = &mut *s {
            s.ring.reset(Some(0));
            s.ring.end(Target::Current);
            (s.now, s.next) = (None, None);
        }
        (self.ahead, self.rested) = (None, None);
        self.deck.sound.order(order, false);
    }

    /// Another song will follow than the one that was read ahead.
    async fn drop_ahead(&mut self) {
        let Some(ahead) = self.ahead.take() else { return };
        let mut s = self.deck.stream.lock().await;
        let Some(s) = &mut *s else { return };
        if s.next.is_some_and(|t| t.song == ahead.id) {
            s.ring.cancel_next();
            s.next = None;
        } else if s.now.is_some_and(|t| t.song == ahead.id)
            && let Some(now) = &self.now
            && self.deck.sound.drop_after(now.id)
        {
            s.ring.reset(Some(0));
            s.ring.end(Target::Current);
            s.now = None;
        }
    }

    /// Follows what the sound has reached. True if the screens change.
    async fn hear<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, passed: u32) -> bool {
        let mut changed = false;
        while let Some(what) = self.deck.sound.reached() {
            let Some(now) = &self.now else { continue };
            let event = match what {
                What::Start(s) if s.song == now.id => {
                    if s.speed != s.wanted {
                        self.complain(Complaint::Speed, &now.name);
                    }
                    let length = s.frames.map(|n| (n / u64::from(s.rate.max(1))) as u32);
                    self.deck.with(|f| {
                        if let (Some(shown), Some(l)) = (&mut f.shown, length)
                            && shown.song == s.song
                        {
                            shown.track.length = l;
                        }
                    });
                    Event::Opened { track: now.track, rate: s.rate, frames: s.frames }
                }
                What::End(id, None) if id == now.id => Event::DecoderEnded,
                What::End(id, Some(c)) if id == now.id => {
                    // What the card did is told already.
                    if now.failed < TRIES {
                        self.complain(c, &now.name);
                    }
                    if self.player.state() == State::Opening { Event::OpenFailed } else { Event::DecoderFailed }
                }
                _ => continue,
            };
            self.tell(card, event).await;
            changed = true;
        }
        if let Some((start, frame)) = self.deck.sound.heard()
            && self.now.as_ref().is_some_and(|n| n.id == start.song)
        {
            let mut out = Actions::default();
            self.player.position(frame, &mut out);
            self.act(card, &out).await;
            // What lies ready goes at the old speed: from here once more.
            let goes = matches!(self.player.state(), State::Playing | State::Paused);
            if goes && start.wanted != self.deck.sound.speed() {
                let ms = (frame * 1000 / u64::from(start.rate.max(1))) as u32;
                self.tell(card, Event::Command(Command::SeekMs(ms))).await;
            }
        }
        match self.player.state() {
            State::Playing if passed > 0 => {
                self.tell(card, Event::Tick { ms: passed }).await;
                // The time to fall asleep may have come.
                changed |= self.player.state() != State::Playing;
            }
            State::Draining if self.deck.sound.ready() == 0 => {
                self.tell(card, Event::Drained).await;
                // What a press on Play would begin.
                if let Some(c) = self.player.current() {
                    let at = self.queue().get(c.item as usize).copied();
                    if let Ok(song) = self.open(card, at, c.item).await {
                        self.now = Some(song);
                    }
                }
                changed = true;
            }
            _ => {}
        }
        if changed {
            self.show();
        }
        changed
    }

    /// Lays out for the screens what the player is at.
    pub(crate) fn show(&mut self) {
        let (player, now) = (&self.player, &self.now);
        let current = player.current();
        let rows_of = (self.queue, player.order());
        let (moved, named) = (rows_of != self.rows_of, self.named);
        self.rows_of = rows_of;
        self.deck.with(|f| {
            if moved {
                f.queue.clear();
            }
            (f.repeat, f.shuffle, f.len) = (player.repeat(), player.shuffled(), player.len());
            let (Some(song), Some(c)) = (now, current) else {
                f.shown = None;
                return;
            };
            let old = f.shown.filter(|s| s.song == song.id);
            let mut shown = old.unwrap_or_else(|| {
                let mut format = Str::new();
                song.kind.chars().for_each(|c| format.push(c.to_ascii_uppercase()));
                let track = hand_apps::services::Track { title: song.name, format, ..Default::default() };
                Shown { song: song.id, track }
            });
            let t = &mut shown.track;
            // A file outside the queue counts as a queue of one.
            let queued = song.item != u32::MAX;
            t.place = if queued { (c.pos + 1).min(65_535) as u16 } else { 1 };
            t.of = if queued { f.len.min(65_535) as u16 } else { 1 };
            if c.rate > 0 {
                t.at = (c.frame / u64::from(c.rate)) as u32;
            }
            if f.no_presses() {
                match player.state() {
                    State::Playing => t.paused = false,
                    State::Opening => t.paused = !self.deck.sound.is_open(),
                    _ => t.paused = true,
                }
            }
            f.shown = Some(shown);
        });
        if self.now.as_ref().is_none_or(|s| s.id != named) {
            self.named = 0;
        }
    }

    async fn press<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, p: Press) {
        let command = match p {
            Press::Play => Command::Play,
            Press::Pause => Command::Pause,
            Press::Next => Command::Next,
            Press::Previous => Command::Prev,
            Press::Seek(song, _) if self.now.as_ref().is_none_or(|n| n.id != song) => return,
            Press::Seek(_, s) => Command::SeekMs(s.saturating_mul(1000)),
            Press::Jump(place) => Command::JumpTo(self.player.item_at(place)),
            Press::Repeat(r) => Command::Repeat(r),
            Press::Shuffle(on) => Command::Shuffle(on),
            Press::Sleep(ms) => Command::SleepAfterMs(ms),
            Press::Scan(on) => return self.set_scan(card, on).await,
            Press::Remove(i) => return self.edit(card, Edit::Remove(i)).await,
            Press::Move(i, true) => return self.edit(card, Edit::MoveUp(i)).await,
            Press::Move(i, false) => return self.edit(card, Edit::MoveDown(i)).await,
            Press::Add(list, row, next) => {
                if let Some(at) = self.song_at(card, list, row).await {
                    let e = if next { Edit::PlayNext(at) } else { Edit::Add(at) };
                    self.edit(card, e).await;
                }
                return;
            }
            Press::Pick(from) => return self.pick(card, from).await,
            Press::AddTo(list) => return self.add_to(card, list),
            Press::PlayList(list, row, shuffle) => return self.fill_from(card, list, row, shuffle).await,
            Press::PlayAll => return self.fill_any(),
            Press::PlayListed(i) => return self.fill_listed(card, i).await,
            Press::PlayFile(alone) => return self.fill_file(card, alone).await,
        };
        // The end of the queue may be another now, or none.
        self.asked = false;
        self.tell(card, Event::Command(command)).await;
    }

    async fn edit<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, e: Edit<Item>) {
        if self.player.is_empty() {
            if let Edit::PlayNext(at) | Edit::Add(at) = e {
                self.shelf.queues[1 - self.side][0] = at;
                self.play_queue(card, 1, 0, false).await;
            }
            return;
        }
        let at = self.player.current().map_or(0, |c| c.pos);
        let order = self.player.order();
        let Some(len) = edit(&mut self.shelf.queues[self.side], self.len, at, order.as_ref(), e) else { return };
        self.len = len;
        self.queue = image::queue_id(self.serial, self.queue());
        self.keep.queue_changed();
        // The songs changed places, also the one that plays.
        if let Some(now) = &mut self.now {
            now.item = at;
        }
        let c = Command::Requeue { id: self.queue, len: len as u32, pos: at };
        self.asked = false;
        self.tell(card, Event::Command(c)).await;
    }

    /// Plays what was put together on the other side.
    pub(crate) async fn play_queue<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        len: usize,
        start: u32,
        shuffle: bool,
    ) {
        (self.side, self.len) = (1 - self.side, len);
        self.queue = image::queue_id(self.serial, self.queue());
        self.keep.queue_changed();
        self.asked = false;
        self.tell(card, Event::Command(Command::Shuffle(shuffle))).await;
        let c = Command::PlayQueue { id: self.queue, len: len as u32, start };
        self.tell(card, Event::Command(c)).await;
        self.show();
    }

    // --------------------------------------------------------- the bytes

    /// Reads a piece of the present file or the next one. With `low`, only if
    /// less than half of what fits is there.
    async fn feed<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, low: bool) -> bool {
        let (want, id) = {
            let s = self.deck.stream.lock().await;
            let Some(s) = &*s else { return false };
            let Some(w) = s.ring.want() else { return false };
            let tape = if w.target == Target::Current { s.now } else { s.next };
            if w.room < if low { s.ring.capacity() / 2 } else { CHUNK } {
                return false;
            }
            let Some(tape) = tape else { return false };
            (w, tape.song)
        };
        let songs = [&mut self.now, &mut self.ahead];
        let song = songs.into_iter().flatten().find(|s| s.id == id);
        let mut got = 0;
        let mut name = None;
        if let Some(song) = song
            && want.at < song.file.size()
        {
            // Up to a sector's end, so that the next read begins with one.
            let n = CHUNK - (want.at % 512) as usize;
            let n = n.min(want.room);
            song.file.set_position(want.at);
            let read = match card.reach(&mut song.file).await {
                Ok(()) => card.read(&mut song.file, &mut self.shelf.chunk[..n]).await,
                Err(e) => Err(e),
            };
            match read {
                Ok(n) => (got, song.failed) = (n, 0),
                Err(Error::Again) => return true,
                Err(e) => {
                    // What is written wrongly is so the next time, too.
                    song.failed += if matches!(e, Error::Corrupt) { TRIES } else { 1 };
                    if song.failed < TRIES {
                        return true;
                    }
                    name = Some(song.name);
                }
            }
        }
        if let Some(name) = name {
            self.complain(Complaint::Card, &name);
        }
        let mut guard = self.deck.stream.lock().await;
        let Some(s) = &mut *guard else { return false };
        let tape = if want.target == Target::Current { s.now } else { s.next };
        // The decoder may have moved on: then the bytes are no use any more.
        if tape.is_some_and(|t| t.song == id) {
            if got > 0 {
                s.ring.put(want.target, want.at, &self.shelf.chunk[..got]);
            } else if s.ring.want().is_some_and(|w| (w.target, w.at) == (want.target, want.at)) {
                s.ring.end(want.target);
            }
        }
        drop(guard);
        self.deck.sound.wake.signal(());
        true
    }

    async fn is_urgent(&self) -> bool {
        let s = self.deck.stream.lock().await;
        s.as_ref().is_some_and(|s| s.now.is_some() && !s.ring.eof() && s.ring.available() < s.ring.capacity() / 4)
    }

    /// Begins to read the file that follows once the present one is read.
    async fn follow<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let Some(now) = self.now.as_ref().map(|s| s.id) else { return false };
        if self.ahead.is_some() || self.lost || !matches!(self.player.state(), State::Playing | State::Paused) {
            return false;
        }
        let read = {
            let s = self.deck.stream.lock().await;
            s.as_ref().is_some_and(|s| s.now.is_none_or(|t| t.song == now && s.ring.eof()))
        };
        if !read {
            return false;
        }
        let Some(item) = self.want_ahead else {
            let ask = !core::mem::replace(&mut self.asked, true);
            if ask {
                self.tell(card, Event::ReaderAtEnd).await;
            }
            return ask;
        };
        let at = self.queue().get(item as usize).copied();
        let Ok(song) = self.open(card, at, item).await else {
            // The player hears of it when it is its turn.
            self.lost = true;
            return true;
        };
        if let Some(s) = &mut *self.deck.stream.lock().await {
            s.ring.begin_next(Some(song.file.size()));
            s.next = Some(Tape { song: song.id, kind: song.kind });
        }
        self.ahead = Some(song);
        self.deck.sound.wake.signal(());
        true
    }

    /// The bytes are ample: there is time for work that nobody waits for.
    async fn has_time(&self) -> bool {
        let s = self.deck.stream.lock().await;
        s.as_ref().is_none_or(|s| s.now.is_none() || s.ring.eof() || s.ring.available() >= s.ring.capacity() / 2)
    }
}
