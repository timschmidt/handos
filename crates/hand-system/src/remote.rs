//! The terminal on `hand-term`, and the hosts to use it on.
//!
//! [`Remote`] belongs to the screens and knows no network. Whoever carries
//! the bytes, SSH or a cable, takes a [`Wish`] from [`Session::take_wish`] and
//! tells with [`Session::set_link`] how it goes. While the link is open it
//! passes what arrives to [`Session::feed`] and sends what is in
//! [`Session::outgoing`]. For SSH, [`Remote::exchange`] does all that.
//!
//! There are [`SESSIONS`] at the same time, each with a terminal and a line of
//! its own. One of them is the one that the screens show; that is what
//! [`Remote`] stands for wherever nothing else is said.

use crate::Work;
use crate::far::{self, Far};
use crate::hosts::{Hosts, Place, Saved};
use crate::inside::{Ask, Inside, Lines, Next, Tell};
use crate::snippets::Snippets;
use crate::ssh::{Answer, Hop, Line, Target};
use core::fmt::{self, Write as _};
use core::ops::{Deref, DerefMut};
use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_apps::services::{
    COLUMNS, Console, Exchange, Host, HostForm, HostState, Link, SESSIONS, SessionRow, Snippet, usual_port,
};
use hand_apps::strings::Strings;
use hand_fs::{BlockDevice, Volume};
use hand_term::{
    Cell, CursorLook, F4X8, F5X8, F6X12, F8X16, Face, Key as TermKey, Look, Marked, Memory, Mods, Rows, Surface,
    Terminal, Unit, cells_for,
};
use hand_ui::{Canvas, Key, Rect, Str, Told, text};
use zeroize::{Zeroize, Zeroizing};

/// Upright, 6 by 12 pixels each.
pub const UPRIGHT: (usize, usize) = (40, 21);
/// The rows for each of [`COLUMNS`]: in 8 by 16 pixels, and in 5 by 8, too.
const ROWS: [usize; 3] = [UPRIGHT.1, 15, 31];

/// Which of [`COLUMNS`] an upright terminal has. With large text the usual ones
/// make place for larger letters; whoever has chosen others keeps them.
fn columns(chosen: usize, large: bool) -> usize {
    if large && chosen == 0 { 1 } else { chosen }
}
/// On its side, 4 by 8 pixels each.
pub const WIDE: (usize, usize) = (80, 28);
/// What is no SSH host: a cable, a program.
const PLAIN: usize = 2;
/// Characters of a changed key that must be typed.
const PROOF: usize = 6;
/// Bytes that wait to be sent; the largest paste.
const OUT: usize = 4096;
/// Answers to the host's questions leave at least the other half of it to what
/// is typed.
const ANSWERS: usize = OUT / 2;
/// What the terminal does at most before keys, pictures and everything else
/// have their turn, counted as in [`Terminal::feed_some`]: some 8 KB of plain
/// text. Of what would cost much more than it is long, the rest comes in the
/// next rounds.
const WORK: u32 = 80_000;
/// The same while nobody can see it.
const WORK_UNSEEN: u32 = WORK / 10;
/// So long, in ms, a program can hold back a picture that it has begun. It may
/// have died meanwhile.
const HOLD_MS: u64 = 500;
/// Scrollback of each: some 1100 lines of ordinary text, or 800.
const HISTORY: usize = if cfg!(feature = "cellular") { 24 << 10 } else { 36 << 10 };

/// What one terminal works in.
struct Sheet {
    cells: [Cell; cells_for(WIDE.0, WIDE.1)],
    marks: [Marked; 64],
    history: [u8; HISTORY],
}

/// What the terminals work in, 110 KB. For PSRAM.
pub struct Paper([Sheet; SESSIONS]);

impl Default for Paper {
    fn default() -> Self {
        Self::new()
    }
}

impl Paper {
    #[must_use]
    pub fn new() -> Self {
        // No `const` in here: that would be a value to copy from, and one of
        // these took 55 KB of the firmware's image.
        Self(core::array::from_fn(|_| Sheet {
            cells: [Cell::BLANK; cells_for(WIDE.0, WIDE.1)],
            marks: [Marked::FREE; 64],
            history: [0; HISTORY],
        }))
    }
}

/// Something for the carrier to do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wish {
    /// Leave whatever there is and go to this host. The size is in
    /// [`Console::console_size`]. Those behind the last SSH host are the
    /// ones of [`Remote::set_plain`].
    Open(usize),
    /// [`Link::NewKey`] was compared and is right.
    Trust,
    /// The key of [`Link::ChangedKey`] was typed off the screen.
    Replace,
    /// [`Link::OldExchange`] was read, and the connection is wanted.
    Anyway,
    /// [`Session::answer`] has the answer to [`Link::Password`] or
    /// [`Link::Question`].
    Answer,
    /// Columns and rows are others now.
    Resize(usize, usize),
    Close,
}

struct Ink<'a, 'b>(&'a mut Canvas<'b>);

impl Surface for Ink<'_, '_> {
    fn cell(&mut self, x: i32, y: i32, width: usize, rows: &[u8]) {
        let mask = u32::MAX << (32 - width.clamp(1, 8));
        for (y, row) in (y..).zip(rows) {
            self.0.bits(x, y, mask, u32::from(*row) << 24);
        }
    }
}

/// One connection, or what is left of it, and its terminal.
pub struct Session<'m> {
    term: Terminal<'m>,
    /// The one that the link is or was with. None until the first.
    host: Option<usize>,
    link: Link,
    /// What `link` says is about the jump host.
    at_jump: bool,
    wide: bool,
    /// One of [`COLUMNS`], for when it is upright.
    columns: usize,
    large: bool,
    out: [u8; OUT],
    waiting: usize,
    wish: Option<Wish>,
    /// Wiped as soon as it was read.
    answer: Answer,
    /// The size to tell after the present wish.
    resized: bool,
    /// Since when a picture is held back, ms.
    held: Option<u64>,
    /// The connection is for files, and the terminal lends its memory.
    for_files: bool,
}

/// See the [module's](self) description.
pub struct Remote<'m> {
    all: [Session<'m>; SESSIONS],
    /// The one that the screens show.
    now: usize,
    pub hosts: Hosts,
    pub(crate) snippets: Snippets,
    inside: Inside,
    /// The shell of the device is in the list, and speaks these words.
    words: Option<&'static Strings>,
    /// There is a card that it can read.
    pub(crate) card: bool,
    /// The device is locked, so the shell does nothing.
    pub(crate) is_locked: bool,
    /// It was locked just now, if only by a lock that takes no code.
    pub(crate) has_to_stop: bool,
    /// It was asked how the device is.
    pub(crate) asks: Option<Tell>,
    plain: [Option<Host>; PLAIN],
    /// Of the one connection that is for files.
    pub(crate) far: Far<'m>,
}

impl<'m> Deref for Remote<'m> {
    type Target = Session<'m>;
    fn deref(&self) -> &Session<'m> {
        &self.all[self.now]
    }
}

impl<'m> DerefMut for Remote<'m> {
    fn deref_mut(&mut self) -> &mut Session<'m> {
        &mut self.all[self.now]
    }
}

impl<'m> Remote<'m> {
    #[must_use]
    pub fn new(paper: &'m mut Paper) -> Self {
        let all = paper.0.each_mut().map(Session::new);
        Self {
            all,
            now: 0,
            hosts: Hosts::default(),
            snippets: Snippets::default(),
            inside: Inside::new(),
            words: None,
            card: false,
            is_locked: false,
            has_to_stop: false,
            asks: None,
            plain: [None; PLAIN],
            far: Far::default(),
        }
    }

    /// One of the [`SESSIONS`].
    pub fn of(&mut self, k: usize) -> &mut Session<'m> {
        &mut self.all[k]
    }

    /// From now on the files of hosts can be seen, by way of `line`, which
    /// [`ssh::run`](crate::ssh::run) has too.
    pub fn set_files(&mut self, line: &'m far::Line) {
        self.far.set_line(line);
    }

    /// Two at most that need no SSH. They stand behind the others.
    pub fn set_plain(&mut self, all: impl IntoIterator<Item = Host>) {
        self.plain = [None; PLAIN];
        self.plain.iter_mut().zip(all).for_each(|(to, h)| *to = Some(h));
    }

    /// From now on the shell of the device is the last of the hosts.
    pub(crate) fn set_inside(&mut self, words: &'static Strings) {
        self.words = Some(words);
    }

    /// Its place in the list.
    fn inside_at(&self) -> Option<usize> {
        self.words.map(|_| self.hosts.len() + self.plain.iter().flatten().count())
    }

    /// Whether host `i` is the shell of the device itself.
    #[must_use]
    pub fn is_inside(&self, i: usize) -> bool {
        self.inside_at() == Some(i)
    }

    /// The session with it, if that is open.
    fn inside_open(&self) -> Option<usize> {
        let i = self.inside_at()?;
        self.all.iter().position(|s| s.host == Some(i) && s.link == Link::Open)
    }

    /// The same as [`exchange`](Self::exchange) for the shell of the device. For
    /// the network it uses the line that is free, as the session is its own.
    fn exchange_inside<M: RawMutex>(
        &mut self,
        k: usize,
        line: &Line<M>,
        offline: Option<&str>,
        words: &'static Strings,
        ms: u64,
    ) -> bool {
        let (me, inside) = (&mut self.all[k], &mut self.inside);
        inside.columns = me.size().0;
        match me.take_wish() {
            Some(Wish::Open(_)) => {
                self.has_to_stop = false;
                line.wish(Wish::Close);
                me.set_link(Link::Open);
                inside.begin(&mut me.say(), words);
            }
            Some(Wish::Close) => {
                line.wish(Wish::Close);
                inside.forget();
                self.asks = None;
                return true;
            }
            _ => {}
        }
        if me.link != Link::Open {
            return false;
        }
        if core::mem::take(&mut self.has_to_stop) || self.is_locked {
            me.sent(me.waiting);
            if inside.stop(&mut me.say()) {
                line.wish(Wish::Close);
            }
            return me.has_picture(true, ms);
        }
        while me.waiting > 0 && self.asks.is_none() {
            let mut buf = [0; 64];
            let n = me.waiting.min(buf.len());
            buf[..n].copy_from_slice(&me.out[..n]);
            let (used, next) = inside.typed(&buf[..n], self.card, &mut me.say(), words);
            me.sent(used);
            match next {
                Next::Nothing => {}
                Next::Exit => {
                    line.wish(Wish::Close);
                    inside.forget();
                    me.set_link(Link::Closed(Str::new()));
                    return true;
                }
                Next::Ask(Ask::Tell(what)) => self.asks = Some(what),
                Next::Ask(Ask::Stop) => line.wish(Wish::Close),
                Next::Ask(Ask::Probe(probe, at, command)) => match offline {
                    Some(why) => inside.answered(why, &mut me.say()),
                    None => {
                        let to = Hop { at, ..Hop::default() };
                        line.open(Target { to, command, probe: Some(probe), ..Target::default() }, [None; 2]);
                    }
                },
            }
        }
        line.shown(|b| {
            _ = me.say().write_str(core::str::from_utf8(b).unwrap_or("?"));
            b.len()
        });
        if let Some(Link::Closed(why)) = line.link() {
            inside.answered(&why, &mut me.say());
        }
        me.has_picture(true, ms)
    }

    /// The answer to [`asks`](Self::asks).
    pub(crate) fn tell(&mut self, text: &str) {
        self.asks = None;
        if let Some(k) = self.inside_open() {
            _ = self.all[k].say().write_str(text);
            self.inside.answered("", &mut self.all[k].say());
        }
    }

    /// Does one piece of what the shell of the device does on the card.
    pub(crate) async fn inside_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Work {
        let (Some(words), Some(k)) = (self.words, self.inside_open()) else { return Work::Idle };
        self.inside.step(card, &mut self.all[k].say(), words).await
    }

    /// The card goes, or is another one.
    pub(crate) fn set_card(&mut self) {
        self.far.set_card();
        if let (Some(words), Some(k)) = (self.words, self.inside_open()) {
            self.inside.card_is_out(&mut self.all[k].say(), words);
        }
    }

    /// Brings everything both ways between the screens and the SSH connection of
    /// session `k`.
    /// `offline` is what to say if there is no network. `seed` finds the SSH
    /// key with a number of the vault. `seen`: the terminal can be on the
    /// screen; if not, less is done at once. `ms` is the time since the start.
    /// True if there is something else to see.
    pub fn exchange<M: RawMutex>(
        &mut self,
        k: usize,
        line: &Line<M>,
        offline: Option<&str>,
        seed: impl Fn(u32) -> Option<Zeroizing<[u8; 32]>>,
        seen: bool,
        ms: u64,
    ) -> bool {
        if let Some(words) = self.words {
            line.set_words(words);
        }
        if let Some(words) = self.words.filter(|_| self.all[k].host.is_some_and(|i| self.is_inside(i))) {
            return self.exchange_inside(k, line, offline, words, ms);
        }
        self.all[k].exchange(&mut self.hosts, line, offline, seed, seen && k == self.now, ms)
    }

    /// Wipes the terminals and what was typed into them: before the device goes
    /// off, since memory outlives a restart.
    pub fn forget(&mut self) {
        self.all.iter_mut().for_each(Session::forget);
        self.inside.forget();
        self.far.clear();
    }

    /// When to call [`Remote::exchange`] again even if nothing happens, ms.
    #[must_use]
    pub fn due(&self) -> Option<u64> {
        self.all.iter().filter_map(|s| s.held).min().map(|t| t + HOLD_MS)
    }

    /// The one that is for files.
    fn files_at(&self) -> Option<usize> {
        self.all.iter().position(|s| s.for_files)
    }

    /// The same as [`exchange`](Self::exchange) for the files of a host, and
    /// right after it. `card`: there is one.
    pub(crate) fn exchange_files(&mut self, card: bool, words: &Strings) -> bool {
        match self.files_at() {
            Some(k) => {
                let s = &mut self.all[k];
                self.far.exchange(s.link == Link::Open, s.term.lend_history(), card, words)
            }
            // Otherwise the memory is the terminal's.
            None => self.far.exchange(false, &mut [], card, words),
        }
    }

    /// The memory where the names of the files lie, for what [`Far`] is asked.
    pub(crate) fn room(&self) -> &[u8] {
        self.files_at().map_or(&[], |k| self.all[k].term.lent_history())
    }

    pub(crate) fn files(&mut self) -> (&mut Far<'m>, &[u8]) {
        let k = self.files_at();
        (&mut self.far, k.map_or(&[], |k| self.all[k].term.lent_history()))
    }

    /// Goes to host `i` in a session that is over, and shows that. False if
    /// there is none, or if the files of another host are open.
    fn go(&mut self, i: usize, for_files: bool) -> bool {
        if for_files && self.files_at().is_some_and(|k| self.all[k].is_live()) {
            return false;
        }
        let same = self.all.iter().position(|s| s.host == Some(i) && s.for_files == for_files);
        let free = |k: &usize| !self.all[*k].is_live();
        // What was read elsewhere stays as long as it can.
        let Some(k) = same.into_iter().chain([self.now]).chain(0..SESSIONS).find(free) else { return false };
        if for_files {
            for s in self.all.iter_mut().filter(|s| s.for_files) {
                s.forget();
                s.for_files = false;
            }
        }
        if for_files || self.all[k].for_files {
            self.far.clear();
        }
        let s = &mut self.all[k];
        // Nothing of the last host stays, not even what was typed there.
        s.term.wipe();
        let (columns, rows) = s.size();
        if !for_files {
            // It may have been turned while the memory was lent.
            _ = s.term.resize(columns, rows);
        }
        (s.host, s.for_files, self.now) = (Some(i), for_files, k);
        self.all[k].start();
        true
    }

    pub(crate) fn open_files(&mut self, i: usize) -> bool {
        self.hosts.get(i).is_some() && self.go(i, true)
    }

    pub(crate) fn is_for_files(&self) -> bool {
        self.for_files
    }

    /// The host that the session in use has to do with now: the jump host as
    /// long as one logs in there.
    fn asking(&self) -> Option<usize> {
        let host = self.host?;
        if self.at_jump && self.is_live() { self.hosts.find(self.hosts.get(host)?.form.via?) } else { Some(host) }
    }

    /// Ends session `k`.
    fn end(&mut self, k: usize) {
        let s = &mut self.all[k];
        if s.link == Link::Open {
            // Nobody comes back to it: the next connection begins empty.
            s.term.wipe();
            if s.for_files {
                self.far.clear();
            }
        }
        // It may not have been read yet, and now nobody will.
        s.answer.wipe();
        (s.wish, s.link) = (Some(Wish::Close), Link::Closed(Str::new()));
    }
}

impl<'m> Session<'m> {
    fn new(sheet: &'m mut Sheet) -> Self {
        let memory = Memory { cells: &mut sheet.cells, marks: &mut sheet.marks, history: &mut sheet.history };
        let Ok(term) = Terminal::new(memory, UPRIGHT.0, UPRIGHT.1) else { unreachable!("the cells are for more") };
        Self {
            term,
            host: None,
            link: Link::Closed(Str::new()),
            at_jump: false,
            wide: false,
            large: false,
            columns: 0,
            out: [0; OUT],
            waiting: 0,
            wish: None,
            answer: Str::new(),
            resized: false,
            held: None,
            for_files: false,
        }
    }

    /// There is a connection, or there will be one.
    fn is_live(&self) -> bool {
        !matches!(self.link, Link::Closed(_))
    }

    fn forget(&mut self) {
        self.sent(usize::MAX);
        self.answer.wipe();
        self.term.wipe();
        self.link = Link::Closed(Str::new());
        (self.wish, self.resized) = (None, false);
    }

    /// Hands over the answer of [`Wish::Answer`], once.
    pub fn answer(&mut self, f: impl FnOnce(&str)) {
        f(&self.answer);
        self.answer.wipe();
    }

    fn exchange<M: RawMutex>(
        &mut self,
        hosts: &mut Hosts,
        line: &Line<M>,
        offline: Option<&str>,
        seed: impl Fn(u32) -> Option<Zeroizing<[u8; 32]>>,
        seen: bool,
        ms: u64,
    ) -> bool {
        let is_plain = self.host.is_some_and(|i| hosts.get(i).is_none());
        if is_plain && !matches!(self.wish, Some(Wish::Open(_))) {
            // What is typed there is not for the line.
            return false;
        }
        match self.take_wish() {
            Some(Wish::Open(_)) if let Some(why) = offline => {
                line.wish(Wish::Close);
                self.set_link(Link::Closed(why.into()));
                return true;
            }
            Some(Wish::Open(i)) => {
                let Some(h) = hosts.get(i) else {
                    // No SSH: whoever carries that must have taken the wish.
                    self.set_link(Link::Closed(Str::new()));
                    return true;
                };
                let to = h.form;
                // One jump host, and not one behind another. If it is gone the
                // connection says so.
                let jump = to.via.map(|id| {
                    let h = hosts.find(id).and_then(|i| hosts.get(i));
                    h.map(|h| h.form).filter(|f| f.via.is_none() && !f.telnet).unwrap_or_default()
                });
                let hop = |f: &HostForm| {
                    let at = Place::of(f);
                    Hop { at, user: f.user, known: hosts.known(&at), old_is_fine: f.old_is_fine }
                };
                let seeds = [jump.and_then(|j| j.key), to.key.filter(|_| !to.telnet)].map(|key| key.and_then(&seed));
                let (size, files, command) = (self.size(), self.for_files, to.command);
                let jump = jump.as_ref().map(hop);
                let t = Target { to: hop(&to), jump, command, size, files, telnet: to.telnet, probe: None };
                line.open(t, seeds.each_ref().map(Option::as_deref));
            }
            Some(Wish::Answer) => self.answer(|a| line.answer(a)),
            Some(w) => line.wish(w),
            None => {}
        }
        if self.for_files {
            // No shell is there that could take it.
            self.sent(usize::MAX);
        } else if self.waiting > 0 {
            let n = line.typed(self.outgoing());
            self.sent(n);
        }
        let mut work = if seen { WORK } else { WORK_UNSEEN };
        let mut fresh = false;
        line.shown(|b| {
            fresh = true;
            self.take_in(b, &mut work)
        });
        let mut news = self.has_picture(fresh, ms);
        if let Some((at, key)) = line.learned() {
            hosts.learn(&at, key);
        }
        if let Some((at, exchange)) = line.agreed_by() {
            hosts.used(&at, exchange);
        }
        if let Some(l) = line.link() {
            self.at_jump = line.is_at_jump();
            self.set_link(l);
            news = true;
        }
        news
    }

    pub fn take_wish(&mut self) -> Option<Wish> {
        let (columns, rows) = self.size();
        self.wish.take().or_else(|| core::mem::take(&mut self.resized).then_some(Wish::Resize(columns, rows)))
    }

    /// What [`Session::take_wish`] would give.
    #[must_use]
    pub fn wish(&self) -> Option<Wish> {
        self.wish
    }

    /// How the connection goes. The screens should hear of it.
    pub fn set_link(&mut self, link: Link) {
        self.link = link;
    }

    /// Takes in what the host sent, in pieces of any size. True if there is
    /// something else to see.
    pub fn feed(&mut self, mut bytes: &[u8]) -> bool {
        while !bytes.is_empty() {
            let n = self.take_in(bytes, &mut { WORK });
            bytes = &bytes[n..];
        }
        self.has_picture(true, 0)
    }

    /// To write into the terminal.
    fn say(&mut self) -> Lines<impl FnMut(&[u8])> {
        Lines(|mut b: &[u8]| {
            while !b.is_empty() {
                let n = self.take_in(b, &mut { WORK });
                b = &b[n..];
            }
        })
    }

    /// Takes in as much of what the host sent as there is `work` for.
    fn take_in(&mut self, bytes: &[u8], work: &mut u32) -> usize {
        let mut all = 0;
        // The answers to a piece of this size fit in the terminal's buffer
        // unless a host asks without end.
        for piece in bytes.chunks(256) {
            let took = self.term.feed_some(piece, work);
            all += took;
            let answers = self.term.replies();
            let end = self.waiting + answers.len();
            // All or nothing, as in `press`.
            if end <= ANSWERS {
                self.out[self.waiting..end].copy_from_slice(answers);
                self.waiting = end;
            }
            self.term.clear_replies();
            if took < piece.len() {
                break;
            }
        }
        all
    }

    /// Whether something changed that can be shown. `fresh`: something came.
    fn has_picture(&mut self, fresh: bool, ms: u64) -> bool {
        // A program in the middle of a new picture says so.
        if self.term.in_update() {
            if fresh {
                self.held.get_or_insert(ms);
            }
            if self.held.is_some_and(|t| ms < t + HOLD_MS) {
                return false;
            }
        }
        self.held = None;
        !self.term.take_damage().is_empty()
    }

    /// What was typed.
    #[must_use]
    pub fn outgoing(&self) -> &[u8] {
        &self.out[..self.waiting]
    }

    /// The first `n` bytes of [`outgoing`](Self::outgoing) are on their way.
    pub fn sent(&mut self, n: usize) {
        let n = n.min(self.waiting);
        self.out.copy_within(n..self.waiting, 0);
        // It may have been a password.
        self.out[self.waiting - n..self.waiting].zeroize();
        self.waiting -= n;
    }

    /// The column and row at a pixel of the picture.
    fn cell_at(&self, x: i32, y: i32) -> (usize, usize) {
        let (face, (columns, rows)) = (self.face(), self.size());
        let (w, h) = (face.width as i32, face.height as i32);
        let at = |v: i32, size, end: usize| usize::try_from(v / size).unwrap_or(0).min(end - 1);
        (at(x, w, columns), at(y, h, rows))
    }

    /// Row `y` of the view as text.
    #[must_use]
    pub fn row_text(&self, y: usize) -> Str<320> {
        let mut row = hand_term::Row::default();
        self.term.row(y, &mut row);
        let mut s = Str::new();
        row.cells().iter().filter(|c| !c.is_spacer()).for_each(|c| s.push(c.ch()));
        s
    }

    /// What the rows say, for a screen reader. In a program that fills the
    /// screen only the line of the cursor is news, and in what has gone by
    /// nothing is.
    fn tell_rows(&self, c: &mut Canvas<'_>, y: i32) {
        let ((columns, rows), look) = (self.size(), self.look(y));
        let here = self.term.cursor().map(|k| k.row);
        let news = !self.term.on_alternate() && self.term.view().0 == 0;
        // If there is too much for it, it misses the oldest.
        for row in here.into_iter().chain((0..rows).rev().filter(|r| Some(*r) != here)) {
            let text = self.row_text(row);
            let (w, h) = (look.face.width as i32, look.face.height as i32);
            let at = Rect::new(0, y + row as i32 * h, columns as i32 * w, h);
            if news || Some(row) == here {
                c.tell_line(at, text.trim_end(), self.term.row_number(row), Some(row) == here);
            } else {
                c.tell(at, |at| Told::Text { at, text: text.trim_end(), goes_on: false });
            }
        }
    }

    /// Columns and rows.
    #[must_use]
    pub fn size(&self) -> (usize, usize) {
        match (self.wide, self.large) {
            (true, false) => WIDE,
            // The same picture with larger letters.
            (true, true) => (WIDE.0 * 4 / 6, WIDE.1 * 8 / 12),
            (false, large) => {
                let i = columns(self.columns, large);
                (COLUMNS[i], ROWS[i])
            }
        }
    }

    fn resize(&mut self) {
        let (columns, rows) = self.size();
        // All sizes fit the memory. Where files are, it is lent.
        self.resized = !self.for_files && self.term.resize(columns, rows).is_ok();
    }

    fn look(&self, y: i32) -> Look {
        Look::new(self.face(), 0, y)
    }

    fn face(&self) -> &'static Face {
        match (self.wide, self.large) {
            (true, false) => &F4X8,
            (true, true) => &F6X12,
            (false, large) => [&F6X12, &F8X16, &F5X8][columns(self.columns, large)],
        }
    }

    /// Goes to `self.host`.
    fn start(&mut self) {
        self.sent(usize::MAX);
        self.answer.wipe();
        (self.link, self.at_jump) = (Link::Connecting, false);
        (self.wish, self.resized) = (self.host.map(Wish::Open), false);
    }

    fn press(&mut self, key: TermKey, mods: Mods) {
        let bytes = self.term.key(key, mods);
        let bytes = bytes.as_slice();
        // All or nothing: half a sequence would be another key.
        if let Some(to) = self.out.get_mut(self.waiting..self.waiting + bytes.len()) {
            to.copy_from_slice(bytes);
            self.waiting += bytes.len();
        }
    }
}

impl Console for Remote<'_> {
    fn host(&self, i: usize) -> Option<Host> {
        let mut h = match self.hosts.get(i) {
            Some(Saved { form: f, .. }) => {
                let port: Str<8> = if f.port == usual_port(f.telnet) { Str::new() } else { text!(":{}", f.port) };
                let known = self.hosts.known(&Place::of(f)).is_some();
                let name = if f.name.is_empty() { f.address.as_str().into() } else { f.name };
                let state = match known {
                    _ if f.telnet => HostState::Plain,
                    true => HostState::Known,
                    false => HostState::New,
                };
                let (user, at) = if f.telnet { ("", "") } else { (f.user.as_str(), "@") };
                Host { name, detail: text!("{user}{at}{}{port}", f.address), state }
            }
            None if self.is_inside(i) => {
                let s = self.words?;
                Host { name: s.inside_name.into(), detail: s.inside_detail.into(), state: HostState::Plain }
            }
            None => (*self.plain.get(i.checked_sub(self.hosts.len())?)?)?,
        };
        if self.all.iter().any(|s| s.host == Some(i) && s.link == Link::Open) {
            h.state = HostState::Connected;
        }
        Some(h)
    }
    fn host_form(&self, i: usize) -> Option<HostForm> {
        self.hosts.get(i).map(|h| h.form)
    }
    fn host_id(&self, i: usize) -> Option<u8> {
        self.hosts.id(i)
    }
    fn host_exchange(&self, i: usize) -> Option<Exchange> {
        self.hosts.get(i)?.exchange
    }
    fn set_host(&mut self, i: usize, h: &HostForm) -> bool {
        // A plain host moves on by one when another comes before it.
        let new = i >= self.hosts.len();
        let done = self.hosts.set(i, h);
        if done && new {
            let end = self.hosts.len();
            self.all.iter_mut().filter_map(|s| s.host.as_mut()).filter(|h| **h + 1 >= end).for_each(|h| *h += 1);
        }
        done
    }
    fn trash_host(&mut self, i: usize) {
        if self.hosts.get(i).is_none() {
            return;
        }
        for k in 0..SESSIONS {
            let s = &mut self.all[k];
            match s.host {
                Some(h) if h == i => {
                    if s.is_live() {
                        self.end(k);
                    }
                    self.all[k].host = None;
                }
                Some(h) if h > i => s.host = Some(h - 1),
                _ => {}
            }
        }
        self.hosts.trash(i);
    }
    fn restore_host(&mut self) {
        let count = self.hosts.len();
        let before: [Option<HostForm>; SESSIONS] =
            self.all.each_ref().map(|s| s.host.and_then(|h| self.hosts.get(h)).map(|h| h.form));
        self.hosts.restore();
        // It may have come in before one in use, and always before those that
        // are no SSH hosts.
        let more = self.hosts.len() - count;
        for (s, before) in self.all.iter_mut().zip(before) {
            if let Some(h) = &mut s.host
                && (*h >= count || self.hosts.get(*h).map(|h| h.form) != before)
            {
                *h += more;
            }
        }
    }
    fn host_in_use(&self) -> Option<usize> {
        self.host.filter(|i| Console::host(self, *i).is_some())
    }
    fn reconnect(&mut self) {
        if self.host_in_use().is_some() {
            if !self.for_files {
                // Out of an editor that is gone, and to a line of its own; what
                // was read before stays.
                self.term.feed(b"\x1b[?1049l\x1b[!p\r\n");
                self.term.clear_replies();
                self.term.view_end();
            }
            self.start();
        }
    }
    fn mark_console(&mut self, x: i32, y: i32, begin: bool) {
        let (column, row) = self.cell_at(x, y);
        if begin {
            self.term.select(row, column, Unit::Word);
        } else {
            self.term.select_to(row, column);
        }
    }
    fn unmark_console(&mut self) {
        self.term.clear_selection();
    }
    fn copy_console(&self, out: &mut dyn fmt::Write) {
        // Its method wants to know the size of what it writes to.
        struct Out<'a>(&'a mut dyn fmt::Write);
        impl fmt::Write for Out<'_> {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                self.0.write_str(s)
            }
        }
        if self.term.has_selection() {
            _ = self.term.copy_selection(&mut Out(out));
            return;
        }
        // Empty rows at the end are no text.
        let mut empty = 0;
        for y in 0..self.size().1 {
            let row = self.row_text(y);
            let row = row.trim_end();
            empty += usize::from(row.is_empty());
            if !row.is_empty() {
                (0..empty).for_each(|_| _ = out.write_char('\n'));
                _ = write!(out, "{row}");
                empty = 1;
            }
        }
    }
    fn connect(&mut self, i: usize) -> bool {
        // There is only one of it.
        if let Some(k) = self.inside_open().filter(|_| self.is_inside(i)) {
            self.now = k;
            return true;
        }
        Console::host(self, i).is_some() && self.go(i, false)
    }
    fn session(&self, k: usize) -> Option<SessionRow> {
        let s = self.all.get(k)?;
        let host = s.host?;
        Some(SessionRow { host, name: Console::host(self, host)?.name, files: s.for_files, is_live: s.is_live() })
    }
    fn session_in_use(&self) -> usize {
        self.now
    }
    fn use_session(&mut self, k: usize) {
        if k < SESSIONS {
            self.now = k;
        }
    }
    fn link(&self) -> Link {
        self.link
    }
    fn trust_key(&mut self) {
        if matches!(self.link, Link::NewKey { .. }) {
            (self.wish, self.link) = (Some(Wish::Trust), Link::Connecting);
        }
    }
    fn replace_key(&mut self, typed: &str) -> bool {
        let Link::ChangedKey { print, .. } = &self.link else { return false };
        let end = print.len().checked_sub(PROOF).and_then(|n| print.get(n..));
        let same = end == Some(typed.trim());
        if same {
            (self.wish, self.link) = (Some(Wish::Replace), Link::Connecting);
        }
        same
    }
    fn connect_anyway(&mut self, always: bool) {
        if self.link != Link::OldExchange {
            return;
        }
        if always && let Some((i, h)) = self.asking().and_then(|i| Some((i, self.hosts.get(i)?))) {
            let form = HostForm { old_is_fine: true, ..h.form };
            // The host is there, so there is room.
            self.hosts.set(i, &form);
        }
        (self.wish, self.link) = (Some(Wish::Anyway), Link::Connecting);
    }
    fn answer_host(&mut self, answer: &str) {
        if matches!(self.link, Link::Password { .. } | Link::Question { .. }) {
            self.answer.wipe();
            self.answer.push_str(answer);
            (self.wish, self.link) = (Some(Wish::Answer), Link::Connecting);
        }
    }
    fn disconnect(&mut self) {
        self.end(self.now);
    }
    fn name(&self) -> Str<32> {
        let title = self.term.title();
        // Before the shell is open, a title could only be a trick.
        if title.is_empty() || self.link != Link::Open {
            return self.asking().and_then(|i| Console::host(self, i)).map_or(Str::new(), |h| h.name.as_str().into());
        }
        title.into()
    }
    fn set_wide(&mut self, wide: bool, large: bool) {
        // The device is turned, and with it all of them.
        for s in self.all.iter_mut().filter(|s| (s.wide, s.large) != (wide, large)) {
            (s.wide, s.large) = (wide, large);
            s.resize();
        }
    }
    fn set_columns(&mut self, i: usize) {
        for s in self.all.iter_mut().filter(|s| s.columns != i && i < COLUMNS.len()) {
            s.columns = i;
            s.resize();
        }
    }
    fn snippet(&self, i: usize) -> Option<Snippet> {
        self.snippets.get(i)
    }
    fn set_snippet(&mut self, i: usize, line: &str) -> bool {
        self.snippets.set(i, line)
    }
    fn trash_snippet(&mut self, i: usize) {
        self.snippets.trash(i);
    }
    fn restore_snippet(&mut self) {
        self.snippets.restore();
    }
    fn console_size(&self) -> (usize, usize) {
        self.size()
    }
    fn draw_console(&self, c: &mut Canvas<'_>, y: i32) {
        let mut look = self.look(y);
        look.cursor = if self.link == Link::Open { CursorLook::Active } else { CursorLook::Off };
        self.term.draw(Rows::ALL, &look, &mut Ink(c));
        if c.is_heard() {
            self.tell_rows(c, y);
        }
    }
    fn type_key(&mut self, k: Key) {
        self.term.view_end();
        let (key, mods) = match k {
            Key::Char(c) => (TermKey::Char(c), Mods::NONE),
            Key::Ctrl(c) => (TermKey::Char(c), Mods::CTRL),
            Key::Alt(c) => (TermKey::Char(c), Mods::ALT),
            Key::Function(n) => (TermKey::F(n), Mods::NONE),
            Key::Delete => (TermKey::Delete, Mods::NONE),
            Key::LineStart => (TermKey::Home, Mods::NONE),
            Key::LineEnd => (TermKey::End, Mods::NONE),
            Key::Enter => (TermKey::Enter, Mods::NONE),
            Key::Backspace => (TermKey::Backspace, Mods::NONE),
            Key::Escape => (TermKey::Escape, Mods::NONE),
            Key::Tab => (TermKey::Tab, Mods::NONE),
            Key::Up => (TermKey::Up, Mods::NONE),
            Key::Down => (TermKey::Down, Mods::NONE),
            Key::Left => (TermKey::Left, Mods::NONE),
            Key::Right => (TermKey::Right, Mods::NONE),
            Key::PageUp => (TermKey::PageUp, Mods::NONE),
            Key::PageDown => (TermKey::PageDown, Mods::NONE),
            _ => return,
        };
        self.press(key, mods);
    }
    fn paste_console(&mut self, text: &str) -> bool {
        self.term.view_end();
        // Counted first, since half a paste could be a dangerous command.
        let mut len = 0;
        self.term.paste(text, |b| len += b.len());
        let fits = self.waiting + len <= OUT;
        if fits {
            let Session { term, out, waiting, .. } = &mut **self;
            term.paste(text, |b| {
                out[*waiting..*waiting + b.len()].copy_from_slice(b);
                *waiting += b.len();
            });
        }
        fits
    }
    fn scroll_console(&mut self, rows: i32) {
        if self.term.on_alternate() {
            // A pager or an editor has no scrollback; it takes arrows, as
            // from the wheel in other terminals.
            let key = if rows > 0 { TermKey::Up } else { TermKey::Down };
            (0..rows.unsigned_abs().min(40)).for_each(|_| self.press(key, Mods::NONE));
        } else {
            self.term.scroll_view(rows as isize);
        }
    }
}
