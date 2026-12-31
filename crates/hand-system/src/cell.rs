//! Calls and text messages over the modem of the 4G model, on `hand-cell`.
//!
//! The screens and the modem live in different tasks with a [`Line`] between them, as with [`crate::post`]: a task with
//! the modem's pins and its UART runs [`run`], and [`Joined::exchange_cell`] carries things to and from it.
//!
//! **Nothing here switches the modem on by itself**: it has power only while the radio `Cellular` is on, which it is
//! after the owner's word alone.
//!
//! **A text message is given to the modem once.** That it was given is written down before; whatever interrupts it
//! afterwards leaves "Perhaps sent", and only the owner sends it again. One that has come stays in the modem until it is
//! in the store. Before the first unlocking the store is closed, and messages wait in the modem.

use crate::bare::Rest;
use crate::joined::Joined;
use crate::talk::{Past, plain};
use core::cell::RefCell;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_sync::signal::Signal;
use embedded_io_async::{Read, Write};
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::Notice;
use hand_apps::services::{Call, CallKind, Modem as State, PastCall, Phone, Radio};
use hand_apps::strings::Strings;
use hand_cell::{Body, Ended, Fate, How, Order, Phase};
use hand_ssh::Time;
use hand_ui::Str;

pub use hand_cell::{Pins, Work};

/// Bytes of one message that came, all its parts together. As much as `hand-cell` puts together.
const TEXT: usize = 4096;
/// Of a bubble, and how near its end it may be cut at a space.
const PIECE: usize = 240;
const CUT: usize = 60;

/// What the owner wants of the modem.
#[derive(Clone, Copy, Debug)]
enum Wish {
    Pin(Str<8>),
    Puk(Str<8>, Str<8>),
    Dial(Str<24>),
    Answer,
    HangUp,
    Mute(bool),
    Speaker(bool),
    Tone(char),
}

/// A part of a message that came.
#[derive(Clone, Copy)]
pub(crate) struct Piece {
    pub from: Str<24>,
    /// By the service centre's clock, 0 if it says none.
    pub sent: u32,
    /// Which part, from 0.
    pub part: u8,
    pub how: Body,
    pub text: Str<PIECE>,
}

/// The call that rings or runs.
#[derive(Clone, Copy)]
struct Talking {
    number: Str<24>,
    incoming: bool,
    /// Seconds since 1970.
    at: u32,
    /// Milliseconds since the start at which somebody took it.
    since: Option<u64>,
    /// The owner did not want it: it is none that they missed.
    declined: bool,
}

/// A queue of fixed size, whose oldest one goes if there is no room.
struct Queue<T, const N: usize>([Option<T>; N]);

impl<T, const N: usize> Queue<T, N> {
    const NEW: Self = Self([const { None }; N]);

    fn put(&mut self, t: T) {
        let i = self.0.iter().position(Option::is_none).unwrap_or_else(|| {
            self.0.rotate_left(1);
            N - 1
        });
        self.0[i] = Some(t);
    }

    fn take(&mut self) -> Option<T> {
        self.take_if(|_| true)
    }

    /// The first one of this kind. No gap stays behind.
    fn take_if(&mut self, f: impl Fn(&T) -> bool) -> Option<T> {
        let i = self.0.iter().position(|t| t.as_ref().is_some_and(&f))?;
        let t = self.0[i].take();
        self.0[i..].rotate_left(1);
        t
    }
}

struct Between {
    wanted: bool,
    /// The device goes off.
    closed: bool,
    /// The messages can be stored.
    open: bool,
    /// Seconds since 1970 when the milliseconds began, if anybody knows.
    epoch: Option<i64>,
    wishes: Queue<Wish, 8>,
    /// The modem could send a text now, and has none.
    asks: bool,
    /// The next one: the store's number, to whom, and what.
    text: Option<(u32, Str<24>, Str<PIECE>)>,
    /// The one that the modem has.
    has: Option<u32>,
    fates: Queue<(u32, Fate), 16>,
    radio: hand_cell::Radio,
    call: Option<Talking>,
    past: Queue<Past, 8>,
    /// One that came: from whom, when, how, and how far it was taken out.
    from: Str<24>,
    sent: u32,
    how: Body,
    came: Str<TEXT>,
    out: usize,
    parts: u8,
    full: bool,
    /// All that came is stored.
    kept: bool,
    /// What the network says of the time, and when it did.
    hint: Option<(u32, u64)>,
}

/// Between the interface and the modem's task. 9 KB, for PSRAM.
pub struct Line<M: RawMutex> {
    state: Mutex<M, RefCell<Between>>,
    /// Something is there for the modem.
    poke: Signal<M, ()>,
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
        let state = Between {
            wanted: false,
            closed: false,
            open: false,
            epoch: None,
            wishes: Queue::NEW,
            asks: false,
            text: None,
            has: None,
            fates: Queue::NEW,
            radio: hand_cell::Radio { phase: Phase::Off, operator: hand_cell::Name::new(), bars: None, roaming: false },
            call: None,
            past: Queue::NEW,
            from: Str::new(),
            sent: 0,
            how: Body::Whole,
            came: Str::new(),
            out: 0,
            parts: 0,
            full: false,
            kept: true,
            hint: None,
        };
        Self { state: Mutex::new(RefCell::new(state)), poke: Signal::new(), news: Signal::new() }
    }

    fn with<T>(&self, f: impl FnOnce(&mut Between) -> T) -> T {
        self.state.lock(|s| f(&mut s.borrow_mut()))
    }

    /// Resolves when [`Joined::exchange_cell`] has something to carry.
    pub async fn news(&self) {
        self.news.wait().await;
    }

    /// The modem has no power, and it can be cut.
    #[must_use]
    pub fn is_off(&self) -> bool {
        self.with(|s| s.radio.phase == Phase::Off)
    }

    /// The owner speaks or somebody rings: the device must not sleep.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.with(|s| s.call.is_some())
    }

    /// Switches the modem on or off. It takes some seconds, see [`is_off`](Self::is_off).
    pub fn set_wanted(&self, on: bool) {
        if self.with(|s| core::mem::replace(&mut s.wanted, on)) != on {
            self.poke.signal(());
        }
    }

    /// Off, whatever the owner has chosen, until this is taken back: before the device loses its own supply.
    pub fn close(&self, closed: bool) {
        self.with(|s| s.closed = closed);
        self.poke.signal(());
    }

    /// The time that the network tells, in seconds since 1970, and the milliseconds since the start at which it did:
    /// a hint, as anybody can be a network.
    pub fn time_hint(&self) -> Option<(u32, u64)> {
        self.with(|s| s.hint.take())
    }

    pub(crate) fn set_world(&self, open: bool, unix: u32, ms: u64) {
        let opened = self.with(|s| {
            s.epoch = (unix != 0).then(|| i64::from(unix) - (ms / 1000) as i64);
            !core::mem::replace(&mut s.open, open) && open
        });
        if opened {
            self.poke.signal(());
        }
    }

    fn wish(&self, w: Wish) {
        self.with(|s| {
            match (w, &mut s.call) {
                (Wish::Dial(_), Some(_)) => return,
                (Wish::Dial(number), None) => {
                    // The page of the call is there before the modem is.
                    s.call = Some(Talking { number, incoming: false, at: 0, since: None, declined: false });
                }
                (Wish::HangUp, Some(c)) => c.declined = true,
                _ => {}
            }
            s.wishes.put(w);
        });
        self.poke.signal(());
    }

    // -- Text messages, for `Talk` ------------------------------------------------

    pub(crate) fn asks(&self) -> bool {
        self.with(|s| s.asks)
    }

    /// Whether this one is with the modem, or is the next.
    pub(crate) fn has(&self, number: u32) -> bool {
        self.with(|s| s.has == Some(number) || s.text.as_ref().is_some_and(|t| t.0 == number))
    }

    pub(crate) fn give(&self, number: u32, to: &str, text: &str) {
        self.with(|s| s.text = Some((number, to.into(), text.into())));
        self.poke.signal(());
    }

    /// True if the modem has not taken it, and will not.
    pub(crate) fn take_back(&self, number: u32) -> bool {
        self.with(|s| s.text.take_if(|t| t.0 == number).is_some())
    }

    pub(crate) fn became(&self) -> Option<(u32, Fate)> {
        self.with(|s| s.fates.take())
    }

    /// The next part of a message that came.
    pub(crate) fn piece(&self) -> Option<Piece> {
        self.with(|s| {
            if !s.full {
                return None;
            }
            let rest = s.came.get(s.out..).unwrap_or("");
            let mut end = rest.floor_char_boundary(PIECE);
            if end < rest.len()
                && let Some(i) = rest[..end].rfind([' ', '\n']).filter(|i| i + 1 >= PIECE - CUT)
            {
                end = i + 1;
            }
            let p =
                Piece { from: s.from, sent: s.sent, part: s.parts, how: s.how, text: rest[..end].trim_end().into() };
            (s.out, s.parts) = (s.out + end, s.parts.saturating_add(1));
            s.full = s.out < s.came.len();
            Some(p)
        })
    }

    /// Whether everything that was taken out is stored.
    pub(crate) fn set_kept(&self, kept: bool) {
        if self.with(|s| {
            let kept = kept && !s.full;
            !core::mem::replace(&mut s.kept, kept) && kept
        }) {
            self.poke.signal(());
        }
    }
}

/// The modem's side of a [`Line`].
struct Desk<'l, M: RawMutex, T> {
    line: &'l Line<M>,
    time: &'l T,
}

impl Between {
    fn unix(&self, ms: u64) -> u32 {
        self.epoch.and_then(|e| u32::try_from(e + (ms / 1000) as i64).ok()).unwrap_or(0)
    }

    /// The call is over, or never was one.
    fn end(&mut self, ms: u64) {
        let Some(c) = self.call.take() else { return };
        let kind = match (c.incoming, c.since.is_some() || c.declined) {
            (false, _) => CallKind::Out,
            (true, true) => CallKind::In,
            (true, false) => CallKind::Missed,
        };
        let seconds = c.since.map_or(0, |t| (ms.saturating_sub(t) / 1000) as u32);
        let at = if c.at == 0 { self.unix(ms) } else { c.at };
        self.past.put(Past { number: c.number, kind, at, seconds });
    }
}

impl<M: RawMutex, T: Time> hand_cell::Owner for Desk<'_, M, T> {
    fn wanted(&self) -> bool {
        self.line.with(|s| s.wanted && !s.closed)
    }

    fn changed(&self) -> impl Future<Output = ()> {
        self.line.poke.wait()
    }

    fn order(&self, may_send: bool) -> Option<Order> {
        let (order, asks) = self.line.with(|s| {
            if let Some(w) = s.wishes.take() {
                return (Some(w.order()), false);
            }
            let text = if may_send { s.text.take() } else { None };
            let asks = may_send && text.is_none();
            let was = core::mem::replace(&mut s.asks, asks);
            let order = text.map(|(id, to, text)| {
                s.has = Some(id);
                Order::Send { id, to: short(&to), text: short(&text) }
            });
            (order, asks != was)
        });
        if asks {
            self.line.news.signal(());
        }
        order
    }

    fn radio(&self, r: &hand_cell::Radio) {
        let ms = self.time.now();
        self.line.with(|s| {
            s.radio = r.clone();
            if r.phase != Phase::Registered {
                s.asks = false;
                // Nobody will call this number now, and not in an hour by surprise.
                if s.wishes.take_if(|w| matches!(w, Wish::Dial(_))).is_some() {
                    s.end(ms);
                }
            }
        });
        self.line.news.signal(());
    }

    fn call(&self, c: &hand_cell::Call) {
        let ms = self.time.now();
        self.line.with(|s| {
            let at = s.unix(ms);
            let incoming = c.how == How::Ringing;
            let new = Talking { number: Str::new(), incoming, at, since: None, declined: false };
            let t = s.call.get_or_insert(new);
            if t.at == 0 {
                t.at = at;
            }
            if !c.number.is_empty() {
                t.number = c.number.as_str().into();
            }
            if c.how == How::Active {
                t.since.get_or_insert(ms);
            }
        });
        self.line.news.signal(());
    }

    fn ended(&self, _: Ended) {
        let ms = self.time.now();
        self.line.with(|s| s.end(ms));
        self.line.news.signal(());
    }

    fn missed(&self, number: &str) {
        let ms = self.time.now();
        self.line.with(|s| {
            let at = s.unix(ms);
            s.past.put(Past { number: number.into(), kind: CallKind::Missed, at, seconds: 0 });
        });
        self.line.news.signal(());
    }

    fn sent(&self, id: u32, fate: Fate) {
        self.line.with(|s| {
            s.has = s.has.filter(|h| *h != id);
            s.fates.put((id, fate));
        });
        self.line.news.signal(());
    }

    fn message(&self, from: &str, sent: u32, text: &str, how: Body) -> bool {
        let taken = self.line.with(|s| {
            if s.full || !s.open || !s.kept {
                return false;
            }
            (s.from, s.sent, s.how) = (from.into(), sent, how);
            s.came = Str::new();
            text.chars().filter(|c| *c == '\n' || !c.is_control()).for_each(|c| s.came.push(c));
            (s.out, s.parts, s.full, s.kept) = (0, 0, true, false);
            true
        });
        if taken {
            self.line.news.signal(());
        }
        taken
    }

    fn kept(&self) -> bool {
        self.line.with(|s| s.kept)
    }

    fn unix(&self) -> u32 {
        let ms = self.time.now();
        self.line.with(|s| s.unix(ms))
    }

    fn time(&self, unix: u32, _: i8) {
        let ms = self.time.now();
        self.line.with(|s| s.hint = Some((unix, ms)));
        self.line.news.signal(());
    }
}

fn short<const N: usize>(s: &str) -> hand_cell::Name<N> {
    let mut out = hand_cell::Name::new();
    _ = out.push_str(s);
    out
}

impl Wish {
    fn order(self) -> Order {
        match self {
            Self::Pin(p) => Order::Pin(short(&p)),
            Self::Puk(puk, pin) => Order::Puk { puk: short(&puk), pin: short(&pin) },
            Self::Dial(n) => Order::Dial(short(&n)),
            Self::Answer => Order::Answer,
            Self::HangUp => Order::HangUp,
            Self::Mute(on) => Order::Mute(on),
            Self::Speaker(on) => Order::Speaker(on),
            Self::Tone(c) => Order::Tone(c),
        }
    }
}

struct Ticks<'t, T>(&'t T);

impl<T: Time> hand_cell::Clock for Ticks<'_, T> {
    fn now(&self) -> u64 {
        self.0.now()
    }
    fn sleep(&self, ms: u64) -> impl Future<Output = ()> {
        self.0.sleep(ms)
    }
}

/// Has the modem for good. `reference` numbers the texts, and need not be the same after a start.
pub async fn run<M: RawMutex, U: Read + Write, P: Pins, T: Time>(
    line: &Line<M>,
    uart: U,
    pins: P,
    time: &T,
    work: &mut Work,
    reference: u8,
) {
    hand_cell::Modem::new(uart, pins, Ticks(time), Desk { line, time }, work, reference).run().await
}

/// What the screens know of the modem. Part of [`Joined`].
#[derive(Default)]
pub struct Handset {
    phase: Phase,
    operator: Str<24>,
    bars: u8,
    roaming: bool,
    call: Option<Talking>,
    muted: bool,
    speaker: bool,
    wishes: [Option<Wish>; 4],
    /// Told already, or still to be told.
    rings: bool,
    missed: Option<Str<24>>,
}

impl Handset {
    fn wish(&mut self, w: Wish) {
        if let Some(free) = self.wishes.iter_mut().find(|f| f.is_none()) {
            *free = Some(w);
        }
    }

    /// For the row in Radios.
    pub(crate) fn detail(&self, words: &Strings) -> Str<48> {
        match state_of(self.phase).place() {
            Some(i) => words.modem_says[i].into(),
            None if self.roaming => hand_ui::text!("{} · {}", self.operator, words.roaming),
            None => self.operator.as_str().into(),
        }
    }
}

fn state_of(p: Phase) -> State {
    match p {
        Phase::Off | Phase::Stopping => State::Off,
        Phase::Starting => State::Starting,
        Phase::NoSim => State::NoSim,
        Phase::Pin(n) => State::Pin(n),
        Phase::Puk(n) => State::Puk(n),
        Phase::BadSim => State::BadSim,
        Phase::Searching => State::Searching,
        Phase::Denied => State::Denied,
        Phase::Registered => State::Ready,
        Phase::Failed => State::Failed,
    }
}

impl<F: NorFlash, R: Rest> Joined<'_, F, R> {
    /// Carries everything to and from [`run`]. Call it after each event, also while locked, and whenever
    /// [`Line::news`] says so; and again as long as it gives a notice other than [`Notice::Changed`].
    pub fn exchange_cell<M: RawMutex>(&mut self, line: &Line<M>) -> Option<Notice> {
        line.set_wanted(self.rest.radio(Radio::Cellular).on == Some(true));
        for w in self.cell.wishes.iter_mut().filter_map(Option::take) {
            line.wish(w);
        }
        let mut news = self.talk.exchange_cell(line, self.words);
        let (radio, call) = line.with(|s| (s.radio.clone(), s.call));
        let h = &mut self.cell;
        let operator = radio.operator.as_str().into();
        let now = (radio.phase, operator, radio.bars.unwrap_or(0), radio.roaming);
        if (h.phase, h.operator, h.bars, h.roaming) != now {
            (h.phase, h.operator, h.bars, h.roaming) = now;
            news = news.or(Some(Notice::Changed));
        }
        let state = |c: &Option<Talking>| c.map(|c| (c.number, c.since.is_some()));
        if state(&h.call) != state(&call) {
            news = news.or(Some(Notice::Changed));
        }
        let ended = h.call.is_some() && call.is_none();
        h.call = call;
        if ended {
            // The next one begins as this one did. Guess: mute ends with the call, the loudspeaker does not.
            h.muted = false;
            if core::mem::take(&mut h.speaker) {
                line.wish(Wish::Speaker(false));
            }
        }
        while let Some(p) = line.with(|s| s.past.take()) {
            if p.kind == CallKind::Missed {
                self.cell.missed = Some(p.number);
            }
            self.talk.add_call(p);
            news = news.or(Some(Notice::Changed));
        }
        if self.name_numbers() {
            news = news.or(Some(Notice::Changed));
        }
        // The banner of the first message from somebody has only the number yet.
        if let Some(Notice::Message { from, chat, .. }) = &mut news {
            *from = hand_apps::services::Messages::chat(&self.talk, *chat).map_or(*from, |c| c.name);
        }
        if matches!(news, Some(Notice::Message { .. })) {
            // The rest in the next round.
            return news;
        }
        if let Some(from) = self.cell.missed.take() {
            return Some(Notice::MissedCall { from: self.who(&from) });
        }
        let rings = call.is_some_and(|c| c.incoming && c.since.is_none());
        if core::mem::replace(&mut self.cell.rings, rings) != rings && rings {
            return Some(Notice::Call);
        }
        news
    }

    /// Looks up whoever is new here, or all of them if the contacts have changed. True if a name is another one now.
    fn name_numbers(&mut self) -> bool {
        let (contacts, mut changed) = (self.organiser.contacts_state(), false);
        while let Some((chat, number)) = self.talk.unnamed(contacts) {
            let who = self.organiser.whose(&number).map_or(Str::new(), |w| w.1);
            changed |= self.talk.set_person(chat, &who, contacts);
        }
        changed
    }

    /// The name of a number, or the number.
    fn who(&self, number: &str) -> Str<32> {
        let name = self.whose(number);
        if name.is_empty() { number.into() } else { name.as_str().into() }
    }
}

impl<F: NorFlash, R: Rest> Phone for Joined<'_, F, R> {
    fn modem(&self) -> State {
        state_of(self.cell.phase)
    }
    fn cell_bars(&self) -> u8 {
        self.cell.bars
    }
    fn open_sim(&mut self, puk: &str, pin: &str) {
        self.cell.wish(if puk.is_empty() { Wish::Pin(pin.into()) } else { Wish::Puk(puk.into(), pin.into()) });
    }
    fn call(&self) -> Option<Call> {
        let c = self.cell.call?;
        let seconds = c.since.map(|t| (self.ms.saturating_sub(t) / 1000) as u32);
        let (muted, speaker) = (self.cell.muted, self.cell.speaker);
        Some(Call { who: self.who(&c.number), number: c.number, seconds, incoming: c.incoming, muted, speaker })
    }
    fn dial(&mut self, number: &str) {
        let number = plain(number);
        if number.is_empty() || self.cell.call.is_some() || self.modem() != State::Ready {
            return;
        }
        self.cell.wish(Wish::Dial(number));
        // The page is open before the modem has heard of it.
        self.cell.call = Some(Talking { number, incoming: false, at: 0, since: None, declined: false });
    }
    fn answer(&mut self) {
        self.cell.wish(Wish::Answer);
    }
    fn hang_up(&mut self) {
        self.cell.wish(Wish::HangUp);
    }
    fn set_call(&mut self, muted: bool, speaker: bool) {
        if muted != self.cell.muted {
            self.cell.wish(Wish::Mute(muted));
        }
        if speaker != self.cell.speaker {
            self.cell.wish(Wish::Speaker(speaker));
        }
        (self.cell.muted, self.cell.speaker) = (muted, speaker);
    }
    fn tone(&mut self, key: char) {
        self.cell.wish(Wish::Tone(key));
    }
    fn past_calls(&self) -> usize {
        self.talk.past_calls()
    }
    fn past_call(&self, i: usize) -> Option<PastCall> {
        self.talk.past_call(i).map(|p| PastCall { who: self.who(&p.number), ..p })
    }
    fn missed_calls(&self) -> u32 {
        self.talk.missed_calls()
    }
    fn see_missed(&mut self) {
        self.talk.see_missed();
    }
    fn text_to(&mut self, number: &str) -> Option<u32> {
        let chat = self.talk.text_to(number)?;
        self.name_numbers();
        Some(chat)
    }
    fn number_of(&self, chat: u32) -> Str<24> {
        self.talk.number_of(chat)
    }
    fn whose(&self, number: &str) -> Str<48> {
        self.organiser.whose(number).map_or(Str::new(), |w| w.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queue_keeps_its_order_and_loses_the_oldest() {
        let mut q = Queue::<u8, 4>::NEW;
        (1..=5).for_each(|i| q.put(i));
        assert_eq!(q.take_if(|i| *i == 3), Some(3));
        assert_eq!(q.take_if(|i| *i == 1), None);
        q.put(6);
        assert_eq!(core::iter::from_fn(|| q.take()).collect::<std::vec::Vec<_>>(), [2, 4, 5, 6]);
    }
}
