//! Wi-Fi as the owner sees it: the networks around, those that are saved, and
//! what the radio has to do next. The radio itself is a task of the firmware;
//! orders and answers pass through [`Line`].
//!
//! - Nothing happens while Wi-Fi is off, or if nothing is saved and nobody
//!   looks at the list: the radio is not even started then. While it finds
//!   nothing to join, it is off between two looks.
//! - Looking for networks sends nothing: the firmware only listens.
//! - A network is joined by itself only if the owner has joined it before, and
//!   it was protected then ([`Saved::choose`]).
//! - Passwords are sealed by the vault, so after a start nothing is joined
//!   before the device was unlocked once.
//!
//! The radio driver cannot do WPA3 yet. Networks with nothing else are listed
//! and cannot be joined; one that offers WPA2 as well is joined with that.

use crate::fetch;
use crate::keeper::Dice;
use crate::kept::{Drawer, Error};
use core::cmp::Reverse;
use core::fmt::Write as _;
use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_sync::channel::{Channel, TrySendError};
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services as shown;
use hand_apps::strings::Strings;
use hand_net::wifi::{Choice, Failure, MAX_SAVED, Network, Offers, Protection, Saved};
pub use hand_net::wifi::{Password, Seen, Ssid};
use hand_ui::Str;
use hand_vault::keys::Sealer;

/// A page of the project, which nobody can encrypt the way to: a network with
/// a sign-in answers in its place. Only the owner has it asked for.
const PAGE: &str = "http://timschmidt.github.io/handos/";

/// As many as one list of what is around holds: the strongest.
pub const FOUND: usize = 24;
const ROWS: usize = FOUND + MAX_SAVED;

pub struct Wanted {
    pub ssid: Ssid,
    /// `None` for an open network, and then nothing else may be accepted;
    /// otherwise at least WPA2.
    pub password: Option<Password>,
}

pub enum Do {
    /// Listen, and send [`News::Seen`]. An existing connection stays.
    Look,
    /// Leave what there is, join this, and get an address.
    Join(Wanted),
    Leave,
    /// Switch the radio off.
    Off,
}

/// An order replaces the one before it, whether that is done or not.
pub struct Order {
    pub id: u8,
    pub what: Do,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trouble {
    Password,
    /// It is not there any more.
    Gone,
    /// It gave no address.
    NoAddress,
    Other,
}

/// Each order gets one answer: `Seen`, `Joined`, `Failed` or `Done`.
#[derive(Clone, Copy, Debug)]
#[allow(clippy::large_enum_variant, reason = "there is no heap, and two of them at a time")]
pub enum News {
    Seen([Option<Seen>; FOUND]),
    Joined,
    Failed(Trouble),
    Done,
    /// The network that was joined is gone, whatever the last order was.
    Lost,
}

pub struct Report {
    /// Of the order.
    pub id: u8,
    pub news: News,
}

/// Between the interface and the radio, 3 KB.
pub struct Line<M: RawMutex> {
    pub orders: Channel<M, Order, 2>,
    pub reports: Channel<M, Report, 2>,
}

impl<M: RawMutex> Line<M> {
    #[must_use]
    pub const fn new() -> Self {
        Self { orders: Channel::new(), reports: Channel::new() }
    }
}

impl<M: RawMutex> Default for Line<M> {
    fn default() -> Self {
        Self::new()
    }
}

/// `Strings::wifi_says`, in its order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Word {
    Untested,
    Joining,
    Saved,
    Open,
    Wpa2,
    NeedsWpa3,
    TooOld,
    Login,
    WrongPassword,
    NotFound,
    NoAddress,
    Failed,
    ForgetFirst,
    Looking,
    NoNetwork,
    ConnectedWpa2,
    UsesWpa2,
    Testing,
    Works,
    SignIn,
    NoInternet,
}

/// What is behind the network that is joined, as far as anybody asked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outside {
    Unknown,
    /// The owner wants to know.
    Wanted,
    /// The question is on its way.
    Asked(u32),
    Known(Word),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Doing {
    Off,
    Idle,
    Looking,
    Joining,
    Leaving,
}

/// A row of the list.
#[derive(Clone, Copy)]
struct Near {
    ssid: Ssid,
    offers: Offers,
    signal: i8,
    /// So many lists it was not in.
    missed: u8,
}

/// Weaker than anything that is received.
const NONE: i8 = i8::MIN;
/// While the owner looks at the list.
const LIST_MS: u64 = 10_000;
/// Then twice as long each time, up to 8 minutes.
const FIRST_MS: u64 = 30_000;
/// For a shorter pause the radio is not switched off.
const SHORT_LOOK_MS: u64 = 5_000;
/// The radio should have answered by then.
const LATE_MS: u64 = 60_000;
/// A connection that was lost so soon was none.
const SHORT_MS: u64 = 30_000;

/// How it can be joined by this radio.
fn way(o: Offers) -> Option<Protection> {
    match o {
        Offers::Open => Some(Protection::None),
        Offers::Wpa2 | Offers::Wpa2Wpa3 => Some(Protection::Wpa2),
        Offers::Broken | Offers::Wpa3 | Offers::Enterprise => None,
    }
}

fn bars(signal: i8) -> u8 {
    [-88, -77, -67, -57].iter().filter(|least| signal >= **least).count() as u8
}

/// The bytes of a name are the network's choice.
fn name(ssid: &Ssid) -> Str<32> {
    let mut out = Str::new();
    for part in ssid.bytes().utf8_chunks() {
        for c in part.valid().chars() {
            out.push(if c.is_control() { '?' } else { c });
        }
        if !part.invalid().is_empty() {
            out.push('?');
        }
    }
    out
}

/// See the [module's](self) description.
pub struct Nets<F: NorFlash> {
    /// `None`: nothing outlives a restart.
    store: Option<Drawer<F>>,
    /// Somebody has a radio. Without one the rest of the system answers.
    open: bool,
    saved: Saved,
    rows: [Option<Near>; ROWS],
    id: u8,
    doing: Doing,
    out: Option<Do>,
    /// When an answer is late, ms.
    late: u64,
    /// What the radio is joining, and whether it is new.
    trying: Option<Network>,
    joined: Option<Network>,
    since: u64,
    trouble: Option<(Ssid, Option<Protection>, Word)>,
    outside: Outside,
    /// Of the last question to the outside.
    asked: u32,
    /// The page that is asked for. See [`hand_net::portal`].
    pub(crate) page: &'static str,
    /// Of this radio.
    pub(crate) address: Option<[u8; 6]>,
    look_at: u64,
    due: Option<u64>,
    /// So many lists had nothing for us.
    vain: u8,
    /// Somebody looks at the list; and it has not been sorted since.
    watched: bool,
    unsorted: bool,
    had_keys: bool,
    ms: u64,
    today: u32,
    changed: bool,
    failed: bool,
}

impl<F: NorFlash> Nets<F> {
    pub(crate) const fn new() -> Self {
        Self {
            store: None,
            open: false,
            saved: Saved::new(),
            rows: [None; ROWS],
            id: 0,
            doing: Doing::Off,
            out: None,
            late: 0,
            trying: None,
            joined: None,
            since: 0,
            trouble: None,
            outside: Outside::Unknown,
            asked: 0,
            page: PAGE,
            address: None,
            look_at: 0,
            due: None,
            vain: 0,
            watched: false,
            unsorted: true,
            had_keys: false,
            ms: 0,
            today: 0,
            changed: false,
            failed: false,
        }
    }

    pub(crate) fn open(&mut self, flash: F) -> Result<(), Error<F>> {
        self.open = true;
        let mut store = Drawer::mount(flash)?;
        let mut buf = [0; 256];
        for place in 0..MAX_SAVED {
            // One that is damaged has to be joined again.
            if let Some(record) = store.get(place as u16 + 1, &mut buf) {
                _ = self.saved.restore(place, record);
            }
        }
        self.store = Some(store);
        self.add_saved();
        Ok(())
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    /// The tunnel is kept there too, behind the networks.
    pub(crate) fn drawer(&mut self) -> Option<&mut Drawer<F>> {
        self.store.as_mut()
    }

    /// True once if something could not be written down.
    pub(crate) fn not_kept(&mut self) -> bool {
        core::mem::take(&mut self.failed)
    }

    /// When [`Nets::exchange`] should come again at the latest, ms since the
    /// start.
    pub(crate) fn due(&self) -> Option<u64> {
        self.due
    }

    fn place(&self, ssid: &Ssid) -> Option<usize> {
        self.saved.iter().find(|(_, n)| n.ssid == *ssid).map(|(i, _)| i)
    }

    fn place_of(&self, n: &Near) -> Option<usize> {
        self.saved.iter().find(|(_, s)| s.ssid == n.ssid && Some(s.protection()) == way(n.offers)).map(|(i, _)| i)
    }

    fn is(&self, n: &Near, what: Option<&Network>) -> bool {
        what.is_some_and(|w| w.ssid == n.ssid && Some(w.protection()) == way(n.offers))
    }

    fn store(&mut self, place: usize) {
        let Some(store) = &mut self.store else { return };
        let key = place as u16 + 1;
        let done = match self.saved.get(place) {
            Some(n) => store.put(key, &n.encode()).map(drop),
            None => store.remove(key),
        };
        self.failed |= done.is_err();
    }

    fn order(&mut self, what: Do) {
        self.id = self.id.wrapping_add(1);
        self.doing = match &what {
            Do::Look => Doing::Looking,
            Do::Join(_) => Doing::Joining,
            Do::Leave => Doing::Leaving,
            Do::Off => Doing::Off,
        };
        self.late = self.ms + LATE_MS;
        self.out = Some(what);
        self.changed = true;
    }

    /// Carries orders to the radio and its answers back. Call it after each
    /// event. `on`: the owner wants Wi-Fi. `watched`: the list is on the
    /// screen. `sealer` is there from the first unlocking on. True if the
    /// screen may show something else now.
    pub(crate) fn exchange<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        on: bool,
        watched: bool,
        sealer: Option<Sealer<'_>>,
        (ms, utc): (u64, i64),
    ) -> bool {
        (self.ms, self.today) = (ms, u32::try_from(utc / 86_400).unwrap_or(0));
        if watched && !core::mem::replace(&mut self.watched, watched) {
            (self.unsorted, self.look_at) = (true, ms);
        }
        self.watched = watched;
        if sealer.is_some() && !core::mem::replace(&mut self.had_keys, sealer.is_some()) {
            self.look_at = ms;
        }
        while let Ok(r) = line.reports.try_receive() {
            self.hear(r, sealer.as_ref());
        }
        let wanted = self.had_keys && self.saved.iter().any(|(_, n)| n.auto);
        let busy = self.joined.is_some() || matches!(self.doing, Doing::Joining | Doing::Leaving);
        let needed = on && (watched || wanted || busy);
        if !needed {
            if self.doing != Doing::Off {
                (self.joined, self.trying, self.trouble) = (None, None, None);
                (self.look_at, self.vain) = (0, 0);
                self.order(Do::Off);
            }
        } else if !matches!(self.doing, Doing::Off | Doing::Idle) && ms >= self.late {
            // It hangs. Off, and anew.
            (self.joined, self.trying) = (None, None);
            self.order(Do::Off);
            self.wait_longer();
        } else if matches!(self.doing, Doing::Off | Doing::Idle)
            && (watched || self.joined.is_none())
            && ms >= self.look_at
        {
            self.order(Do::Look);
        } else if self.doing == Doing::Idle && !watched && self.joined.is_none() && self.look_at > ms + SHORT_LOOK_MS {
            self.order(Do::Off);
        }
        self.due = match self.doing {
            Doing::Looking | Doing::Joining | Doing::Leaving => Some(self.late),
            // Somebody looks, or a network is to be found.
            Doing::Off | Doing::Idle => (needed && (watched || self.joined.is_none())).then_some(self.look_at),
        };
        if let Some(what) = self.out.take()
            && let Err(TrySendError::Full(o)) = line.orders.try_send(Order { id: self.id, what })
        {
            self.out = Some(o.what);
        }
        if self.joined.is_none() {
            self.outside = Outside::Unknown;
        }
        core::mem::take(&mut self.changed)
    }

    /// The owner wants to know where the network leads.
    pub(crate) fn test(&mut self) {
        if self.joined.is_some() && !matches!(self.outside, Outside::Asked(_)) {
            (self.outside, self.changed) = (Outside::Wanted, true);
        }
    }

    /// Carries that question to the task on the network, and the answer back.
    /// `online`: there is a network that can be used. True if the screen may
    /// show something else now.
    pub(crate) fn ask_outside<M: RawMutex>(&mut self, line: &fetch::Line<M>, online: bool) -> bool {
        let before = self.outside;
        if let Some((n, r)) = line.test_news()
            && self.outside == Outside::Asked(n)
        {
            self.outside = Outside::Known(match r {
                Ok(true) => Word::Works,
                Ok(false) => Word::SignIn,
                Err(_) => Word::NoInternet,
            });
        }
        if self.outside == Outside::Wanted {
            self.asked = self.asked.wrapping_add(1);
            self.outside = if online {
                line.order_test(self.asked, self.page);
                Outside::Asked(self.asked)
            } else {
                Outside::Known(Word::NoInternet)
            };
        }
        before != self.outside
    }

    fn outside(&self) -> Option<Word> {
        match self.outside {
            Outside::Unknown => None,
            Outside::Wanted | Outside::Asked(_) => Some(Word::Testing),
            Outside::Known(w) => Some(w),
        }
    }

    pub(crate) fn address(&self) -> Str<17> {
        let mut out = Str::new();
        for (i, b) in self.address.iter().flatten().enumerate() {
            _ = write!(out, "{}{b:02X}", if i == 0 { "" } else { ":" });
        }
        out
    }

    fn wait_longer(&mut self) {
        let pause = if self.watched { LIST_MS } else { FIRST_MS << self.vain.min(4) };
        self.look_at = self.ms + pause;
        self.vain = self.vain.saturating_add(1);
    }

    fn hear(&mut self, r: Report, sealer: Option<&Sealer<'_>>) {
        self.changed = true;
        let secs = self.ms / 1000;
        if matches!(r.news, News::Lost) {
            let Some(n) = self.joined.take() else { return };
            if self.ms.saturating_sub(self.since) < SHORT_MS
                && let Some(place) = self.place(&n.ssid)
            {
                self.saved.failed(place, Failure::Other, secs);
            }
            if self.doing == Doing::Idle {
                (self.look_at, self.vain) = (self.ms, 0);
            }
            return;
        }
        if r.id != self.id || self.doing == Doing::Off {
            return;
        }
        self.doing = Doing::Idle;
        match r.news {
            News::Seen(list) => {
                self.merge(&list);
                self.wait_longer();
                if self.joined.is_none()
                    && let Some(sealer) = sealer
                {
                    self.join_saved(&list, sealer);
                }
            }
            News::Joined => {
                let Some(n) = self.trying.take() else { return };
                self.outside = Outside::Unknown;
                (self.joined, self.since, self.trouble) = (Some(n), self.ms, None);
                (self.look_at, self.vain) = (self.ms + LIST_MS, 0);
                // Only now is it known that the password is right. Without a
                // free place it is joined, but not saved.
                let place = match self.place(&n.ssid) {
                    Some(p) if self.saved.get(p) == Some(&n) => Some((p, false)),
                    _ => self.saved.put(n).ok().map(|p| (p, true)),
                };
                if let Some((p, new)) = place
                    && (self.saved.joined(p, self.today) || new)
                {
                    self.store(p);
                }
            }
            News::Failed(why) => {
                self.wait_longer();
                let Some(n) = self.trying.take() else { return };
                let (word, failure) = match why {
                    Trouble::Password => (Word::WrongPassword, Failure::WrongPassword),
                    Trouble::Gone => (Word::NotFound, Failure::Other),
                    Trouble::NoAddress => (Word::NoAddress, Failure::Other),
                    Trouble::Other => (Word::Failed, Failure::Other),
                };
                self.trouble = Some((n.ssid, Some(n.protection()), word));
                // A new password that is wrong says nothing about the old one.
                if let Some(p) = self.place(&n.ssid).filter(|p| self.saved.get(*p) == Some(&n)) {
                    self.saved.failed(p, failure, secs);
                }
            }
            News::Done | News::Lost => {}
        }
    }

    /// Joins one of the saved networks, if there is one.
    fn join_saved(&mut self, list: &[Option<Seen>; FOUND], sealer: &Sealer<'_>) {
        let Some(any) = list.iter().flatten().next() else { return };
        // What this radio cannot join must not be in the way.
        let mut seen = [Seen { offers: Offers::Broken, ..*any }; FOUND];
        for (to, s) in seen.iter_mut().zip(list.iter().flatten().filter(|s| way(s.offers).is_some())) {
            *to = *s;
        }
        if let Choice::Join { place, .. } = self.saved.choose(&seen, None, self.ms / 1000)
            && let Some(n) = self.saved.get(place).copied()
        {
            self.try_to(n, sealer);
        }
    }

    fn try_to(&mut self, n: Network, sealer: &Sealer<'_>) {
        let Ok(password) = n.password(sealer) else {
            // The lock was made anew since, or the record is damaged.
            if let Some(p) = self.place(&n.ssid) {
                (0..2).for_each(|_| self.saved.failed(p, Failure::WrongPassword, self.ms / 1000));
            }
            self.trouble = Some((n.ssid, Some(n.protection()), Word::WrongPassword));
            return;
        };
        (self.trying, self.joined, self.trouble) = (Some(n), None, None);
        self.order(Do::Join(Wanted { ssid: n.ssid, password }));
    }

    /// Puts a new list into the rows. While somebody looks at them they keep
    /// their places.
    fn merge(&mut self, list: &[Option<Seen>; FOUND]) {
        let anew = !self.watched || core::mem::take(&mut self.unsorted);
        if anew {
            self.rows = [None; ROWS];
        }
        self.rows.iter_mut().flatten().for_each(|r| r.missed = r.missed.saturating_add(1));
        for s in list.iter().flatten() {
            let same = |r: &&mut Near| r.ssid == s.ssid && way(r.offers) == way(s.offers);
            if let Some(r) = self.rows.iter_mut().flatten().find(same) {
                // Several stations may have one name.
                let signal = if r.missed == 0 { r.signal.max(s.signal) } else { s.signal };
                *r = Near { ssid: s.ssid, offers: s.offers, signal, missed: 0 };
            } else if self.rows.iter().flatten().filter(|r| self.place_of(r).is_none()).count() < FOUND {
                self.add(Near { ssid: s.ssid, offers: s.offers, signal: s.signal, missed: 0 });
            }
        }
        // Listening for a tenth of a second misses one now and then.
        self.rows.iter_mut().flatten().filter(|r| r.missed >= 3).for_each(|r| r.signal = NONE);
        self.add_saved();
        if anew {
            let mut rows = self.rows;
            rows.sort_unstable_by_key(|r| {
                Reverse(r.map(|r| (self.is(&r, self.joined.as_ref()), self.place_of(&r).is_some(), r.signal)))
            });
            self.rows = rows;
        }
    }

    fn add(&mut self, n: Near) {
        if let Some(free) = self.rows.iter_mut().find(|r| r.is_none()) {
            *free = Some(n);
        }
    }

    /// Those that are not around are listed too, so that they can be
    /// forgotten.
    fn add_saved(&mut self) {
        for place in 0..MAX_SAVED {
            let Some(n) = self.saved.get(place) else { continue };
            let offers = match n.protection() {
                Protection::None => Offers::Open,
                Protection::Wpa2 | Protection::Wpa3 => Offers::Wpa2,
            };
            let near = Near { ssid: n.ssid, offers, signal: NONE, missed: 0 };
            if !self.rows.iter().flatten().any(|r| r.ssid == n.ssid && way(r.offers) == way(offers)) {
                self.add(near);
            }
        }
    }

    pub(crate) fn networks(&self) -> usize {
        self.rows.iter().flatten().count()
    }

    /// A list came in since somebody opened the page.
    pub(crate) fn are_known(&self) -> bool {
        self.watched && !self.unsorted
    }

    fn row(&self, i: usize) -> Option<Near> {
        self.rows.iter().flatten().nth(i).copied()
    }

    pub(crate) fn network(&self, i: usize, words: &Strings) -> Option<shown::Network> {
        let n = self.row(i)?;
        let connected = self.is(&n, self.joined.as_ref());
        let saved = self.place_of(&n).is_some_and(|p| !self.saved.needs_password(p));
        let trouble = self.trouble.filter(|t| t.0 == n.ssid && t.1 == way(n.offers)).map(|t| t.2);
        let word = match trouble {
            _ if connected && let Some(w) = self.outside() => w,
            _ if connected && way(n.offers) == Some(Protection::Wpa2) => Word::ConnectedWpa2,
            // Those that anybody can join often want a sign-in.
            _ if connected => Word::Untested,
            _ if self.is(&n, self.trying.as_ref()) => Word::Joining,
            Some(t) => t,
            None if saved => Word::Saved,
            None => match n.offers {
                Offers::Open => Word::Open,
                Offers::Wpa2 => Word::Wpa2,
                // It could do better, but the driver cannot.
                Offers::Wpa2Wpa3 => Word::UsesWpa2,
                Offers::Wpa3 => Word::NeedsWpa3,
                Offers::Broken => Word::TooOld,
                Offers::Enterprise => Word::Login,
            },
        };
        Some(shown::Network {
            name: name(&n.ssid),
            state: words.wifi_says[word as usize].into(),
            bars: bars(n.signal),
            // For one that cannot be joined nobody should type a password.
            locked: way(n.offers) == Some(Protection::Wpa2),
            connected,
            saved,
            wants_sign_in: connected && self.outside() == Some(Word::SignIn),
        })
    }

    /// For the page of all radios, while Wi-Fi is on.
    pub(crate) fn detail(&self, words: &Strings) -> Str<48> {
        let word = match (&self.joined, &self.trying, self.doing) {
            (Some(_), ..) if let Outside::Known(w @ (Word::SignIn | Word::NoInternet)) = self.outside => w,
            (Some(n), ..) => return name(&n.ssid).as_str().into(),
            (None, Some(_), _) => Word::Joining,
            (None, None, Doing::Looking) => Word::Looking,
            _ => Word::NoNetwork,
        };
        words.wifi_says[word as usize].into()
    }

    /// The owner wants this one. An empty password: the one that is saved.
    pub(crate) fn join(&mut self, i: usize, password: &str, sealer: Option<Sealer<'_>>, random: &mut Dice) {
        let Some(n) = self.row(i) else { return };
        self.changed = true;
        // The lock is open while somebody can touch the list.
        let (Some(way), Some(sealer)) = (way(n.offers), sealer) else { return };
        let mut say = |w| self.trouble = Some((n.ssid, Some(way), w));
        if self.saved.iter().any(|(_, s)| s.ssid == n.ssid && s.protection() != way) {
            // Perhaps somebody else uses the name, without a password.
            return say(Word::ForgetFirst);
        }
        let known = self.place_of(&n).and_then(|p| self.saved.get(p)).copied();
        let wanted = match known.filter(|_| password.is_empty()) {
            Some(k) => Ok(k),
            None => {
                let password = (way != Protection::None).then_some(password);
                Network::new(n.ssid, way, password, &sealer, random)
            }
        };
        match wanted {
            Ok(w) => self.try_to(w, &sealer),
            Err(hand_net::wifi::Error::Password) => self.trouble = Some((n.ssid, Some(way), Word::WrongPassword)),
            Err(_) => self.trouble = Some((n.ssid, Some(way), Word::Failed)),
        }
    }

    /// Leaves the network and deletes its password.
    pub(crate) fn forget(&mut self, i: usize) {
        let Some(n) = self.row(i) else { return };
        let Some(place) = self.place_of(&n) else { return };
        self.saved.remove(place);
        self.store(place);
        self.trouble = None;
        if self.is(&n, self.joined.as_ref()) || self.is(&n, self.trying.as_ref()) {
            (self.joined, self.trying) = (None, None);
            self.look_at = self.ms;
            self.order(Do::Leave);
        }
        self.changed = true;
    }
}
