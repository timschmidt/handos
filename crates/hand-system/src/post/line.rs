//! What lies between the screens and the connection: see [`super`].

use super::{Dice, LONGEST};
use core::cell::RefCell;
use embassy_sync::blocking_mutex::{Mutex, raw::RawMutex};
use embassy_sync::signal::Signal;
use hand_rns::Address;
use hand_rns::identity::Public;
use hand_rns::stamp::STAMP;
use hand_ui::Str;
use zeroize::Zeroize;

/// People who are remembered: those that the owner keeps or has written with,
/// and those that were only heard.
pub const FRIENDS: usize = 24;
/// Messages that are under way at the same time. The others wait in the store.
pub const OUT: usize = 6;
/// Of a message from outside: as much as a bubble holds.
const PIECE: usize = 240;
/// One that is cut begins anew after a space, if there is one in the last of
/// so many bytes.
const CUT: usize = 60;
/// The longest message always has room if nothing else waits.
const PIECES: usize = 13;
const _: () = assert!((LONGEST + 1).div_ceil(PIECE - CUT) < PIECES);
/// Strangers that were heard and are not yet in the list.
const HEARD: usize = 6;

/// Who we are and where we go. Everything here is of the owner's making.
#[derive(Clone, Copy, PartialEq)]
pub struct Account {
    pub server: Str<64>,
    pub port: u16,
    /// Both private keys. Overwritten when the line gets another account.
    pub secret: [u8; 64],
    /// What everybody hears who hears us.
    pub name: Str<32>,
    /// The work for our announces, once it is done.
    pub stamp: Option<[u8; STAMP]>,
    /// The owner wants the connection.
    pub on: bool,
    /// Announce at each connection.
    pub by_itself: bool,
    /// Listen to people whom the owner does not know.
    pub strangers: bool,
}

/// How the connection goes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Way {
    /// The owner does not want one, or has not said where to.
    #[default]
    Off,
    /// There is no network.
    Offline,
    Connecting,
    /// The server does not answer, or has ended it. It is tried again.
    Failed,
    Open,
}

/// What became of our announce.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Told {
    #[default]
    Nothing,
    /// The work for it is being done, or it waits for a connection.
    Soon,
    /// Seconds since 1970.
    At(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Became {
    /// Not sent yet.
    Waiting,
    /// It has left at least once, and nobody has confirmed it.
    Sent,
    /// Its receiver has signed that it is there.
    Delivered,
    /// Nobody will try again.
    Failed,
}

/// A message on its way out. Address, time and text make its id: the same
/// ones give the same message, however often it is sent.
#[derive(Clone, Copy)]
pub(super) struct Out {
    pub number: u32,
    pub to: Address,
    pub time: u32,
    pub text: Str<240>,
    pub became: Became,
    /// The screens do not know yet.
    news: bool,
}

/// Somebody who has a place in the list.
#[derive(Clone, Copy)]
pub struct Known {
    pub address: Address,
    /// The owner has written to them or kept them. The others were only heard,
    /// or have written, and make room.
    pub mine: bool,
    /// `None` until their announce came.
    pub public: Option<Public>,
}

#[derive(Clone, Copy)]
pub struct Heard {
    pub address: Address,
    pub public: Public,
    /// As they call themselves.
    pub name: Str<32>,
    pub hops: u8,
}

/// A message, or a part of a longer one.
#[derive(Clone, Copy)]
pub struct Piece {
    pub from: Address,
    pub public: Option<Public>,
    /// By the sender's clock.
    pub time: u32,
    pub hops: u8,
    /// Its signature was checked with the sender's key. Without, anybody can
    /// have written it.
    pub proven: bool,
    /// Which part of the message, from 0.
    pub part: u8,
    pub text: Str<PIECE>,
}

/// A queue of fixed size.
struct Queue<T, const N: usize> {
    all: [Option<T>; N],
    at: usize,
    len: usize,
}

impl<T: Copy, const N: usize> Queue<T, N> {
    const NEW: Self = Self { all: [None; N], at: 0, len: 0 };

    fn room(&self) -> usize {
        N - self.len
    }

    /// The oldest one goes if there is no room.
    fn put(&mut self, t: T) {
        if self.len == N {
            self.take();
        }
        self.all[(self.at + self.len) % N] = Some(t);
        self.len += 1;
    }

    fn take(&mut self) -> Option<T> {
        let t = self.all[self.at].take()?;
        (self.at, self.len) = ((self.at + 1) % N, self.len - 1);
        Some(t)
    }

    fn clear(&mut self) {
        while self.take().is_some() {}
    }
}

pub(super) struct State {
    pub account: Option<Account>,
    /// Another number: whoever has a connection for the one before ends it.
    pub number: u32,
    pub online: bool,
    /// Seconds since 1970 when the milliseconds began, if anybody knows.
    epoch: Option<i64>,
    pub announce: bool,
    pub known: [Option<Known>; FRIENDS],
    /// Somebody else is known now.
    pub known_changed: bool,
    pub out: [Option<Out>; OUT],
    way: Way,
    told: Told,
    made: Option<[u8; STAMP]>,
    heard: Queue<Heard, HEARD>,
    pieces: Queue<Piece, PIECES>,
}

impl State {
    /// Whether a connection is wanted now.
    pub fn goes(&self) -> bool {
        self.online && self.account.as_ref().is_some_and(|a| a.on && !a.server.is_empty() && a.port != 0)
    }

    pub fn unix(&self, ms: u64) -> Option<u32> {
        u32::try_from(self.epoch? + (ms / 1000) as i64).ok()
    }
}

/// What passes between the screens and the connection, 9 KB. For PSRAM.
pub struct Line<M: RawMutex> {
    state: Mutex<M, RefCell<State>>,
    pub(super) poke: Signal<M, ()>,
    news: Signal<M, ()>,
}

impl<M: RawMutex> Default for Line<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: RawMutex> Line<M> {
    #[must_use]
    pub const fn new() -> Self {
        let state = State {
            account: None,
            number: 0,
            online: false,
            epoch: None,
            announce: false,
            known: [None; FRIENDS],
            known_changed: false,
            out: [None; OUT],
            way: Way::Off,
            told: Told::Nothing,
            made: None,
            heard: Queue::NEW,
            pieces: Queue::NEW,
        };
        Self { state: Mutex::new(RefCell::new(state)), poke: Signal::new(), news: Signal::new() }
    }

    pub(super) fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        self.state.lock(|s| f(&mut s.borrow_mut()))
    }

    // -- the side of the screens ----------------------------------------------

    /// Waits until the connection has something for the screens.
    pub async fn news(&self) {
        self.news.wait().await;
    }

    /// The network and the clock, as they are now. `unix` is 0 if nobody knows
    /// the time: then nothing is sent, as each message carries it.
    pub fn set_world(&self, online: bool, unix: u32, ms: u64) {
        let changed = self.with(|s| {
            let was = (s.online, s.epoch.is_some());
            s.online = online;
            s.epoch = (unix != 0).then(|| i64::from(unix) - (ms / 1000) as i64);
            was != (s.online, s.epoch.is_some())
        });
        if changed {
            self.poke.signal(());
        }
    }

    /// This is who we are from now on. `None`: nobody, and nothing of the one
    /// before stays here.
    pub fn set_account(&self, a: Option<&Account>) {
        self.with(|s| {
            if s.account.as_ref() == a {
                return;
            }
            let way = |a: &Account| (a.server, a.port, a.secret, a.on);
            if s.account.as_ref().map(way) != a.map(way) {
                s.number = s.number.wrapping_add(1);
            }
            if s.account.map(|a| a.secret) != a.map(|a| a.secret) {
                (s.announce, s.told, s.made) = (false, Told::Nothing, None);
                s.out = [None; OUT];
                s.heard.clear();
                s.pieces.clear();
            }
            if let Some(old) = &mut s.account {
                old.secret.zeroize();
            }
            s.account = a.copied();
        });
        self.poke.signal(());
    }

    /// Tells everybody that we are here, as soon as that is possible.
    pub fn announce(&self) {
        self.with(|s| {
            if s.account.is_some() {
                (s.announce, s.told) = (true, Told::Soon);
            }
        });
        self.poke.signal(());
    }

    /// The people in the list, by their places.
    pub fn set_known(&self, i: usize, who: Option<Known>) {
        self.with(|s| {
            if let Some(k) = s.known.get_mut(i) {
                *k = who;
                s.known_changed = true;
            }
        });
        self.poke.signal(());
    }

    #[must_use]
    pub fn has_room(&self) -> bool {
        self.with(|s| s.out.iter().any(Option::is_none))
    }

    /// Sends this until its receiver has it. False if there is no room now.
    /// The same `number` tells what becomes of it.
    pub fn send(&self, number: u32, to: Address, time: u32, text: &str) -> bool {
        let out = Out { number, to, time, text: text.into(), became: Became::Waiting, news: false };
        let done = self.with(|s| s.out.iter_mut().find(|o| o.is_none()).map(|o| *o = Some(out)).is_some());
        if done {
            self.poke.signal(());
        }
        done
    }

    /// Whether [`send`](Self::send) got this and nothing final came of it yet.
    #[must_use]
    pub fn holds(&self, number: u32) -> bool {
        self.with(|s| s.out.iter().flatten().any(|o| o.number == number))
    }

    /// Whatever is not `wanted` any more is not sent again.
    pub fn keep_out(&self, wanted: impl Fn(u32) -> bool) {
        self.with(|s| s.out.iter_mut().filter(|o| o.is_some_and(|o| !wanted(o.number))).for_each(|o| *o = None));
    }

    /// What became of a message, one after the other. After the last two of
    /// [`Became`] nothing more comes about it.
    pub fn became(&self) -> Option<(u32, Became)> {
        let news = self.with(|s| {
            let o = s.out.iter_mut().find(|o| o.is_some_and(|o| o.news))?;
            let out = o.as_mut()?;
            out.news = false;
            let news = (out.number, out.became);
            if matches!(out.became, Became::Delivered | Became::Failed) {
                *o = None;
            }
            Some(news)
        });
        if news.is_some() {
            // There may be room for the next one.
            self.poke.signal(());
        }
        news
    }

    pub fn heard(&self) -> Option<Heard> {
        self.with(|s| s.heard.take())
    }

    pub fn piece(&self) -> Option<Piece> {
        self.with(|s| s.pieces.take())
    }

    /// The work for our announces, once: keep it, it is good for ever.
    pub fn made(&self) -> Option<[u8; STAMP]> {
        self.with(|s| s.made.take())
    }

    #[must_use]
    pub fn state(&self) -> (Way, Told) {
        self.with(|s| (s.way, s.told))
    }

    // -- the side of the connection -------------------------------------------

    pub(super) fn tell_way(&self, way: Way) {
        if self.with(|s| core::mem::replace(&mut s.way, way) != way) {
            self.news.signal(());
        }
    }

    pub(super) fn tell_told(&self, told: Told) {
        if self.with(|s| core::mem::replace(&mut s.told, told) != told) {
            self.news.signal(());
        }
    }

    /// Our announce has its work.
    pub(super) fn tell_made(&self, stamp: [u8; STAMP]) {
        self.with(|s| {
            s.made = Some(stamp);
            if let Some(a) = &mut s.account {
                a.stamp = Some(stamp);
            }
        });
        self.news.signal(());
    }

    pub(super) fn tell_became(&self, number: u32, became: Became) {
        self.with(|s| {
            let Some(o) = s.out.iter_mut().flatten().find(|o| o.number == number) else { return };
            // A late proof counts, and nothing takes one back.
            if o.became != became && o.became != Became::Delivered {
                (o.became, o.news) = (became, true);
            }
        });
        self.news.signal(());
    }

    /// Whoever has this address, if they are in the list.
    pub(super) fn who(&self, a: &Address) -> Option<Known> {
        self.with(|s| s.known.iter().flatten().find(|k| k.address == *a).copied())
    }

    /// `tell`: the screens should look now, and not only when something else
    /// happens.
    pub(super) fn tell_heard(&self, h: Heard, tell: bool) {
        self.with(|s| s.heard.put(h));
        if tell {
            self.news.signal(());
        }
    }

    /// Hands over a message in pieces, all of it or nothing.
    pub(super) fn tell_message(&self, head: &Piece, title: &[u8], content: &[u8]) -> bool {
        let done = self.with(|s| {
            let mut n = 0;
            pieces(title, content, |_| n += 1);
            if n > s.pieces.room() {
                return false;
            }
            let mut part = 0;
            pieces(title, content, |t| {
                s.pieces.put(Piece { part, text: t.into(), ..*head });
                part += 1;
            });
            true
        });
        if done {
            self.news.signal(());
        }
        done
    }
}

/// Fills `out` with characters of a text that anybody may have written.
fn clean<'a>(b: &'a [u8]) -> impl Iterator<Item = char> + 'a {
    let bad = |c: &core::str::Utf8Chunk<'a>| (!c.invalid().is_empty()).then_some('?');
    let all = b.utf8_chunks().flat_map(move |c| c.valid().chars().chain(bad(&c)));
    all.filter(|c| *c == '\n' || !c.is_control())
}

/// Cuts a message into bubbles, at a space if there is one near the end. The
/// title stands in front, in a line of its own.
pub(super) fn pieces(title: &[u8], content: &[u8], mut f: impl FnMut(&str)) {
    let (mut now, mut any): (Str<PIECE>, bool) = (Str::new(), false);
    let gap = (!title.is_empty() && !content.is_empty()).then_some('\n');
    for c in clean(title).chain(gap).chain(clean(content)) {
        if now.len() + c.len_utf8() > PIECE {
            let cut = now.rfind([' ', '\n']).map(|i| i + 1).filter(|i| *i >= PIECE - CUT);
            let cut = cut.unwrap_or(now.len());
            f(now[..cut].trim_end());
            now = Str::from(&now[cut..]);
            any = true;
        }
        now.push(c);
    }
    if !now.trim().is_empty() || !any {
        f(now.trim());
    }
}

/// For the traits of `hand-rns`.
pub(super) struct Rng(pub Dice);

impl hand_rns::Random for Rng {
    fn fill(&mut self, out: &mut [u8]) {
        (self.0)(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    use std::string::String;
    use std::vec::Vec;

    fn cut(title: &str, content: &[u8]) -> Vec<String> {
        let mut all = Vec::new();
        pieces(title.as_bytes(), content, |t| all.push(t.into()));
        all
    }

    #[test]
    fn a_long_message_loses_nothing() {
        assert_eq!(cut("", b"Hello"), ["Hello"]);
        assert_eq!(cut("News", b"Hello\r\n you"), ["News\nHello\n you"]);
        assert_eq!(cut("", b""), [""], "what has no text is there all the same");
        assert_eq!(cut("", b"a\xffb\x07c"), ["a?bc"]);
        let words: String = (0..400).map(|i| std::format!("w{i} ")).collect();
        let all = cut("", words.as_bytes());
        assert!(all.len() > 5 && all.iter().all(|p| p.len() <= PIECE));
        assert_eq!(all.join(" "), words.trim_end());
        // One word without an end, of letters with two bytes.
        let long = "é".repeat(500);
        assert_eq!(cut("", long.as_bytes()).concat(), long);
        // Whatever comes fits, if nothing else waits.
        for b in [&b"\xff"[..], b" x", "é ".as_bytes(), b"abcdefgh"] {
            let all = b.repeat(LONGEST / b.len());
            assert!(cut("", &all).len() <= PIECES);
        }
    }

    #[test]
    fn a_message_comes_whole_or_not_at_all() {
        let line = Line::<NoopRawMutex>::new();
        let head = Piece { from: [1; 16], public: None, time: 5, hops: 1, proven: false, part: 0, text: Str::new() };
        let long = [b'x'; 1400];
        assert!(line.tell_message(&head, b"", &long));
        assert!(line.tell_message(&head, b"", &long));
        assert!(!line.tell_message(&head, b"", &long), "there is no room, so its sender hears nothing");
        assert_eq!(core::iter::from_fn(|| line.piece()).count(), 12);
        assert!(line.tell_message(&head, b"", &long));
    }

    #[test]
    fn a_proof_is_never_taken_back() {
        let line = Line::<NoopRawMutex>::new();
        assert!(line.send(7, [1; 16], 5, "a"));
        line.tell_became(7, Became::Sent);
        assert_eq!((line.became(), line.became()), (Some((7, Became::Sent)), None));
        line.tell_became(7, Became::Delivered);
        line.tell_became(7, Became::Failed);
        assert_eq!((line.became(), line.became()), (Some((7, Became::Delivered)), None));
        // Its place is free again.
        assert!((0..OUT as u32).all(|i| line.send(i, [1; 16], 5, "a")) && !line.has_room());
    }

    #[test]
    fn nothing_of_an_old_identity_stays() {
        let line = Line::<NoopRawMutex>::new();
        let a = Account {
            server: "192.0.2.1".into(),
            port: 4242,
            secret: [9; 64],
            name: "Us".into(),
            stamp: None,
            on: true,
            by_itself: false,
            strangers: true,
        };
        line.set_account(Some(&a));
        line.send(7, [1; 16], 5, "a");
        line.announce();
        line.set_account(Some(&Account { name: "We".into(), ..a }));
        assert!(!line.with(|s| s.out[0].is_none()), "another name is no other identity");
        line.set_account(None);
        assert!(line.with(|s| s.account.is_none() && s.out.iter().all(Option::is_none) && !s.announce));
    }
}
