//! What lies between the screens and the connection: see [`super`].

use super::{Dice, LARGEST};
use core::cell::RefCell;
use embassy_sync::blocking_mutex::{Mutex, raw::RawMutex};
use embassy_sync::signal::Signal;
use hand_rns::Address;
use hand_rns::identity::Public;
use hand_rns::lxmf::png_field;
use hand_rns::stamp::STAMP;
use hand_ui::Str;
use zeroize::Zeroize;

/// People who are remembered: those that the owner keeps or has written with,
/// and those that were only heard.
pub const FRIENDS: usize = 24;
/// Messages that are under way at the same time. The others wait in the store.
pub const OUT: usize = 6;
/// A text of up to so many bytes goes in one packet and is handed over at
/// once. Of a longer one only its number and size lie here: the text is fetched
/// from the store when it is its turn, one at a time.
pub const SHORT: usize = 240;
/// Messages from outside that wait to be stored, and the bytes of all of them:
/// the longest one always has room if little else waits.
pub(super) const LETTERS: usize = 8;
const TRAY: usize = LARGEST + 1024;
/// So many bytes are copied while the other side has to wait.
const CHUNK: usize = 512;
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
    /// So many hundredths of a long one have left.
    Going(u8),
    /// It has left at least once, and nobody has confirmed it.
    Sent,
    /// Its receiver has signed that it is there.
    Delivered,
    /// Nobody will try again.
    Failed,
    /// The same, as its receiver does not take it: too long, or not wanted.
    Refused,
    /// The same, as its receiver asks for more work than we do.
    Demanding,
}

impl Became {
    /// Nothing more comes of it.
    #[must_use]
    pub fn is_final(self) -> bool {
        matches!(self, Self::Delivered | Self::Failed | Self::Refused | Self::Demanding)
    }
}

/// A message on its way out. Address, time and text make its id: the same
/// ones give the same message, however often it is sent.
#[derive(Clone, Copy)]
pub(super) struct Out {
    pub number: u32,
    pub to: Address,
    pub time: u32,
    pub until: u32,
    /// All of it if it is short, else nothing.
    pub text: Str<SHORT>,
    /// Bytes of the whole text.
    pub len: usize,
    pub became: Became,
    /// The screens do not know yet.
    news: bool,
}

impl Out {
    pub fn is_long(&self) -> bool {
        self.len > SHORT
    }
}

/// What [`Line::send`] is to bring to somebody.
#[derive(Clone, Copy)]
pub struct Errand<'a> {
    /// By which one hears what becomes of it. Not 0.
    pub number: u32,
    pub to: Address,
    /// In the message, and so a part of its id: the same each time.
    pub time: u32,
    /// When it is given up. Both in seconds since 1970.
    pub until: u32,
    /// The text, and how long it is. If that is more than [`SHORT`], only the
    /// length counts: see [`Line::wanted`]. One with a picture always counts as longer.
    pub text: &'a str,
    pub len: usize,
}

/// The one long message whose turn it is, or one whose picture is to be shown.
struct Page {
    /// Whose text this is, and whose is wanted; 0 for none.
    number: u32,
    wanted: u32,
    /// Bytes of the text, and where a picture begins and ends. Between them is what makes it a field of the message.
    len: usize,
    picture: (usize, usize),
    text: [u8; LARGEST],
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

/// A message, without its text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Letter {
    /// For [`Line::took`].
    pub ticket: u32,
    pub from: Address,
    pub public: Option<Public>,
    /// By the sender's clock.
    pub time: u32,
    pub hops: u8,
    /// Its signature was checked with the sender's key. Without, anybody can
    /// have written it.
    pub proven: bool,
    /// The beginning of the message's id: the same message has the same one
    /// however often it comes.
    pub id: [u8; 8],
    /// Bytes of its picture, behind the text. Nobody has looked at them.
    pub picture: u16,
}

/// Something that one of the owner's people wanted to send and that is larger
/// than a message may be here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TooLarge {
    pub from: Address,
    pub bytes: u32,
}

/// Letters that wait to be stored: their texts one after the other in a ring.
struct Tray {
    heads: Queue<(Letter, usize), LETTERS>,
    text: [u8; TRAY],
    at: usize,
    used: usize,
    /// Another number when it was emptied: what was half in is gone.
    turn: u32,
}

impl Tray {
    const NEW: Self = Self { heads: Queue::NEW, text: [0; TRAY], at: 0, used: 0, turn: 0 };

    /// Writes `b` behind what is there, `skip` bytes further.
    fn put(&mut self, skip: usize, b: &[u8]) {
        let from = (self.at + self.used + skip) % TRAY;
        let n = b.len().min(TRAY - from);
        self.text[from..from + n].copy_from_slice(&b[..n]);
        self.text[..b.len() - n].copy_from_slice(&b[n..]);
    }

    /// Copies out the bytes from `skip` on of what came first.
    fn copy(&self, skip: usize, out: &mut [u8]) {
        let from = (self.at + skip) % TRAY;
        let n = out.len().min(TRAY - from);
        let (a, b) = out.split_at_mut(n);
        a.copy_from_slice(&self.text[from..from + n]);
        b.copy_from_slice(&self.text[..b.len()]);
    }

    fn clear(&mut self) {
        self.heads.clear();
        self.text.fill(0);
        (self.at, self.used, self.turn) = (0, 0, self.turn.wrapping_add(1));
    }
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
    tray: Tray,
    page: Page,
    /// Tickets of letters, and whether they are stored.
    took: Queue<(u32, bool), LETTERS>,
    large: Queue<TooLarge, 4>,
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

/// What passes between the screens and the connection, 16 KB. For PSRAM.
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
            tray: Tray::NEW,
            page: Page { number: 0, wanted: 0, len: 0, picture: (0, 0), text: [0; LARGEST] },
            took: Queue::NEW,
            large: Queue::NEW,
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
                s.tray.clear();
                s.took.clear();
                s.large.clear();
                (s.page.number, s.page.wanted) = (0, 0);
                s.page.text.fill(0);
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
    pub fn send(&self, e: &Errand<'_>) -> bool {
        let Errand { number, to, time, until, len, .. } = *e;
        let text = if len > SHORT { "" } else { e.text }.into();
        let out = Out { number, to, time, until, text, len, became: Became::Waiting, news: false };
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

    /// The long message whose turn it is. Its text is to be given now.
    #[must_use]
    pub fn wanted(&self) -> Option<u32> {
        self.with(|s| Some(s.page.wanted).filter(|n| *n != 0 && *n != s.page.number))
    }

    /// The whole text of a message and its picture, the same each time.
    pub fn give(&self, number: u32, text: &str, picture: &[u8]) {
        let head = png_field(picture.len() as u16);
        let head = if picture.is_empty() { &[][..] } else { &head };
        let from = text.len() + head.len();
        let end = from + picture.len();
        self.with(|s| s.page.number = 0);
        if end > LARGEST {
            return;
        }
        let mut at = 0;
        for part in [text.as_bytes(), head, picture].into_iter().flat_map(|p| p.chunks(CHUNK)) {
            self.with(|s| s.page.text[at..][..part.len()].copy_from_slice(part));
            at += part.len();
        }
        self.with(|s| (s.page.number, s.page.len, s.page.picture) = (number, text.len(), (from, end)));
        self.poke.signal(());
    }

    /// Bytes of the picture of a message from `at` on, into `out`: how many there were. `None` if something else was
    /// [given](Self::give) since.
    pub fn picture(&self, number: u32, at: usize, out: &mut [u8]) -> Option<usize> {
        let most = out.len().min(CHUNK);
        self.with(|s| {
            let (from, end) = s.page.picture;
            let there = s.page.text.get(from..end).filter(|_| s.page.number == number)?.get(at..).unwrap_or(&[]);
            let n = there.len().min(most);
            out[..n].copy_from_slice(&there[..n]);
            Some(n)
        })
    }

    /// What became of a message, one after the other. After one that
    /// [is final](Became::is_final) nothing more comes about it.
    pub fn became(&self) -> Option<(u32, Became)> {
        let news = self.with(|s| {
            let o = s.out.iter_mut().find(|o| o.is_some_and(|o| o.news))?;
            let out = o.as_mut()?;
            out.news = false;
            let news = (out.number, out.became);
            if out.became.is_final() {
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

    /// The next message for the owner and its text, which goes into `out`, and its picture behind it.
    /// Answer with [`took`](Self::took).
    pub fn letter<'o>(&self, out: &'o mut [u8; LARGEST]) -> Option<(Letter, &'o str)> {
        let (letter, len) = self.with(|s| s.tray.heads.all[s.tray.heads.at])?;
        let text = &mut out[..len.min(LARGEST)];
        for (i, part) in text.chunks_mut(CHUNK).enumerate() {
            self.with(|s| s.tray.copy(i * CHUNK, part));
        }
        self.with(|s| {
            s.tray.heads.take();
            (s.tray.at, s.tray.used) = ((s.tray.at + len) % TRAY, s.tray.used - len);
        });
        // It was a text when it went in.
        let text = &text[..text.len() - usize::from(letter.picture).min(text.len())];
        Some((letter, core::str::from_utf8(text).unwrap_or("")))
    }

    /// Whether a letter is in the store now, or was before. Only then its
    /// sender hears that it has arrived.
    pub fn took(&self, ticket: u32, stored: bool) {
        self.with(|s| s.took.put((ticket, stored)));
        self.poke.signal(());
    }

    /// Something of the owner's people that could not be taken.
    pub fn too_large(&self) -> Option<TooLarge> {
        self.with(|s| s.large.take())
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
            if o.became != became && !o.became.is_final() || became == Became::Delivered {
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

    /// Hands over a message, all of it or nothing. The title stands in front,
    /// in a line of its own.
    pub(super) fn tell_letter(&self, head: Letter, title: &[u8], content: &[u8], picture: &[u8]) -> bool {
        let gap = (!title.is_empty() && !content.is_empty()).then_some('\n');
        // Whoever cleans it makes nothing longer.
        let most = title.len() + usize::from(gap.is_some()) + content.len() + picture.len();
        let turn = self.with(|s| {
            let room = s.tray.heads.room() > 0 && TRAY - s.tray.used >= most && most <= LARGEST;
            room.then_some(s.tray.turn)
        });
        let Some(turn) = turn else { return false };
        // Nobody else puts anything in, and what is taken out makes only room.
        let (mut now, mut len): (Str<CHUNK>, usize) = (Str::new(), 0);
        let mut put = |now: &mut Str<CHUNK>| {
            self.with(|s| s.tray.put(len, now.as_bytes()));
            len += now.len();
            now.clear();
        };
        for c in clean(title).chain(gap).chain(clean(content)) {
            if now.len() + c.len_utf8() > CHUNK {
                put(&mut now);
            }
            now.push(c);
        }
        put(&mut now);
        for part in picture.chunks(CHUNK) {
            self.with(|s| s.tray.put(len, part));
            len += part.len();
        }
        let head = Letter { picture: picture.len() as u16, ..head };
        let done = self.with(|s| {
            let same = s.tray.turn == turn;
            if same {
                s.tray.heads.put((head, len));
                s.tray.used += len;
            }
            same
        });
        if done {
            self.news.signal(());
        }
        done
    }

    /// What the owner's side says of the letters.
    pub(super) fn took_one(&self) -> Option<(u32, bool)> {
        self.with(|s| s.took.take())
    }

    pub(super) fn tell_large(&self, t: TooLarge) {
        self.with(|s| s.large.put(t));
        self.news.signal(());
    }

    /// The text of a long message and its fields, if they are here. Otherwise they are asked for.
    pub(super) fn text<'o>(&self, number: u32, out: &'o mut [u8]) -> Option<(&'o [u8], &'o [u8])> {
        let len = self.with(|s| {
            let here = s.page.number == number;
            s.page.wanted = number;
            here.then_some((s.page.len, s.page.picture.1))
        });
        let Some((len, end)) = len else {
            self.news.signal(());
            return None;
        };
        let out = out.get_mut(..end)?;
        for (i, part) in out.chunks_mut(CHUNK).enumerate() {
            let same = self.with(|s| {
                part.copy_from_slice(&s.page.text[i * CHUNK..][..part.len()]);
                s.page.number == number
            });
            if !same {
                return None;
            }
        }
        Some(out.split_at(len))
    }
}

/// The characters of a text that anybody may have written.
fn clean<'a>(b: &'a [u8]) -> impl Iterator<Item = char> + 'a {
    let bad = |c: &core::str::Utf8Chunk<'a>| (!c.invalid().is_empty()).then_some('?');
    let all = b.utf8_chunks().flat_map(move |c| c.valid().chars().chain(bad(&c)));
    all.filter(|c| *c == '\n' || !c.is_control())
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
    use super::super::LONGEST;
    use super::*;
    use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    use std::string::String;

    fn errand(number: u32, text: &str) -> Errand<'_> {
        Errand { number, to: [1; 16], time: 5, until: 9, text, len: text.len() }
    }

    const HEAD: Letter =
        Letter { ticket: 1, from: [1; 16], public: None, time: 5, hops: 1, proven: false, id: [0; 8], picture: 0 };

    fn through(line: &Line<NoopRawMutex>, title: &str, content: &[u8]) -> String {
        assert!(line.tell_letter(HEAD, title.as_bytes(), content, b""));
        let mut out = [0; LARGEST];
        let (head, text) = line.letter(&mut out).unwrap();
        assert_eq!(head, HEAD);
        text.into()
    }

    #[test]
    fn a_long_message_loses_nothing() {
        let line = Line::new();
        assert_eq!(through(&line, "", b"Hello"), "Hello");
        assert_eq!(through(&line, "News", b"Hello\r\n you"), "News\nHello\n you");
        assert_eq!(through(&line, "", b""), "", "what has no text is there all the same");
        assert_eq!(through(&line, "", b"a\xffb\x07c"), "a?bc");
        // Whatever comes fits, wherever the ring stands, and no letter is cut in two.
        for b in ["\u{e9}", "abcdefg ", "€", "x"] {
            let all = b.repeat(LARGEST / b.len());
            assert_eq!(through(&line, "", all.as_bytes()), all);
        }
        assert_eq!(through(&line, "", &[0xff; LARGEST]).len(), LARGEST);
        assert!(!line.tell_letter(HEAD, b"", &[b'x'; LARGEST + 1], b""));
        assert!(!line.tell_letter(HEAD, b"x", &[b'x'; LARGEST - 1], b""), "the line of the title counts");
    }

    #[test]
    fn a_message_comes_whole_or_not_at_all() {
        let line = Line::<NoopRawMutex>::new();
        let long = [b'x'; 2500];
        assert!(line.tell_letter(HEAD, b"", &long, b"") && line.tell_letter(HEAD, b"", &long, b""));
        assert!(!line.tell_letter(HEAD, b"", &long, b""), "there is no room, so its sender hears nothing");
        let mut out = [0; LARGEST];
        assert_eq!(core::iter::from_fn(|| line.letter(&mut out).map(|l| l.1.len())).count(), 2);
        assert!((0..LETTERS).all(|_| line.tell_letter(HEAD, b"", b"short", b"")));
        assert!(!line.tell_letter(HEAD, b"", b"short", b""));
    }

    #[test]
    fn a_long_text_is_fetched_when_it_is_wanted() {
        let line = Line::<NoopRawMutex>::new();
        let (long, mut out) = ("0123456789".repeat(300), [0; LONGEST]);
        assert!(line.send(&errand(7, &long)));
        assert_eq!((line.with(|s| s.out[0].unwrap().text), line.wanted()), (Str::new(), None));
        assert_eq!((line.text(7, &mut out), line.wanted()), (None, Some(7)));
        line.give(7, &long, b"");
        assert_eq!((line.text(7, &mut out), line.wanted()), (Some((long.as_bytes(), &b""[..])), None));
        assert_eq!((line.text(8, &mut out), line.wanted()), (None, Some(8)));
    }

    #[test]
    fn a_picture_goes_along_both_ways() {
        let line = Line::<NoopRawMutex>::new();
        let (picture, mut out) = ((0..3000).map(|i| i as u8).collect::<std::vec::Vec<_>>(), [0; LARGEST]);
        // In, wherever the ring stands.
        for _ in 0..5 {
            assert!(line.tell_letter(HEAD, b"", b"a\xffb", &picture));
            let (head, text) = line.letter(&mut out).unwrap();
            assert_eq!((usize::from(head.picture), text), (3000, "a?b"));
            assert_eq!(out[3..3003], picture);
        }
        assert!(!line.tell_letter(HEAD, b"", b"text", &[0; LARGEST - 3]));
        // Out, as a field, and to be looked at.
        let all = |n| {
            let (mut all, mut part) = (std::vec::Vec::new(), [0; 700]);
            while let Some(n) = line.picture(n, all.len(), &mut part).filter(|n| *n > 0) {
                all.extend_from_slice(&part[..n]);
            }
            all
        };
        line.give(7, "Look", &picture);
        let (text, fields) = line.text(7, &mut out).unwrap();
        assert_eq!((text, hand_rns::lxmf::picture(fields)), (&b"Look"[..], Some(&picture[..])));
        assert_eq!((all(7), line.picture(8, 0, &mut [0; 9])), (picture, None));
        // What does not fit is not given in part.
        line.give(7, "Look", &[0; LARGEST]);
        assert_eq!(line.picture(7, 0, &mut [0; 9]), None);
        line.give(7, "Look", b"");
        assert_eq!((line.text(7, &mut out), all(7).len()), (Some((&b"Look"[..], &b""[..])), 0));
    }

    #[test]
    fn a_proof_is_never_taken_back() {
        let line = Line::<NoopRawMutex>::new();
        assert!(line.send(&errand(7, "a")));
        line.tell_became(7, Became::Sent);
        assert_eq!((line.became(), line.became()), (Some((7, Became::Sent)), None));
        line.tell_became(7, Became::Delivered);
        line.tell_became(7, Became::Failed);
        assert_eq!((line.became(), line.became()), (Some((7, Became::Delivered)), None));
        // Its place is free again.
        assert!((0..OUT as u32).all(|i| line.send(&errand(i, "a"))) && !line.has_room());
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
        line.send(&errand(7, "a"));
        line.announce();
        line.set_account(Some(&Account { name: "We".into(), ..a }));
        assert!(!line.with(|s| s.out[0].is_none()), "another name is no other identity");
        line.set_account(None);
        assert!(line.with(|s| s.account.is_none() && s.out.iter().all(Option::is_none) && !s.announce));
    }
}
