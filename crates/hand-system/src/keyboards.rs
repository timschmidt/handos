//! Bluetooth keyboards as the owner sees them: those that are paired, those
//! around, and what the radio has to do next. The radio itself is
//! `hand_blue::host`, a task of the firmware; orders and answers pass through
//! its [`Line`].
//!
//! - The radio is not started while Bluetooth is off, or if nothing is paired
//!   and nobody looks at the page.
//! - What pairing left is sealed by the vault as the passwords of Wi-Fi are. So
//!   after a start no keyboard can type before the device was unlocked once, on
//!   its own keys. And if the lock was made anew, all have to be paired again.
//! - On battery the radio stops after [`TIRED_MS`] without a key or a touch, as
//!   the device cannot sleep while it runs. It goes on when somebody uses the
//!   device.

use crate::keeper::Dice;
use crate::kept::{Drawer, Error};
use embassy_sync::blocking_mutex::raw::RawMutex;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{Keyboard, KeyboardStep as Step, KeyboardTrouble as Fault, Search};
use hand_apps::strings::Strings;
use hand_blue::bond::{Address, Bond, MAX_BONDS};
use hand_blue::bond::{Name, SECRET, clean};
use hand_blue::line::{Bonds, FOUND, Found, News, Order, Trouble};
pub use hand_blue::line::{Line, Stroke};
use hand_ui::Str;
use hand_vault::keys::{OVERHEAD, Sealer};
use zeroize::Zeroizing;

/// Without a key or a touch, on battery.
pub const TIRED_MS: u64 = 5 * 60_000;
/// The radio had no room for an order: soon again.
const AGAIN_MS: u64 = 50;
/// Whoever hears that the radio rests wants to know if a keyboard went with it.
const JUST_NOW_MS: u64 = 3000;

const SEALED: usize = SECRET + OVERHEAD;
const NAME: usize = 24;
const VERSION: u8 = 1;
/// Version, length of the name, name, what is sealed.
const RECORD: usize = 2 + NAME + SEALED;
/// In the store, behind the places of the keyboards, which begin at 1.
const OWN: u16 = 0x20;

/// `Strings::keyboard_says`, in its order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Word {
    Connected,
    ConnectedUnchecked,
    Paired,
    Found,
    Unnamed,
    Starting,
    Waits,
    NonePaired,
    Looking,
    Rests,
    Tired,
    Broken,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Off,
    Starting,
    On,
    /// Somebody else needs its memory.
    Rests,
    /// Until it says that it is off.
    Stopping,
}

/// A keyboard as it lies in the store.
#[derive(Clone, Copy)]
struct Record {
    name: Name,
    sealed: [u8; SEALED],
}

impl Record {
    fn new(b: &Bond, sealer: &Sealer<'_>, random: &mut Dice) -> Option<Self> {
        let mut r = Self { name: b.name, sealed: [0; SEALED] };
        let secret = Zeroizing::new(b.secret());
        sealer.seal(&[b"bluetooth", b.name.as_bytes()], &*secret, &mut r.sealed, random).ok()?;
        Some(r)
    }

    fn open(&self, sealer: &Sealer<'_>) -> Option<Bond> {
        let mut sealed = Zeroizing::new(self.sealed);
        let plain = sealer.open(&[b"bluetooth", self.name.as_bytes()], &mut *sealed).ok()?;
        Bond::open(self.name, plain)
    }

    fn encode(&self) -> [u8; RECORD] {
        let mut b = [0; RECORD];
        b[..2].copy_from_slice(&[VERSION, self.name.len() as u8]);
        b[2..2 + self.name.len()].copy_from_slice(self.name.as_bytes());
        b[2 + NAME..].copy_from_slice(&self.sealed);
        b
    }

    fn decode(b: &[u8]) -> Option<Self> {
        let b: &[u8; RECORD] = b.try_into().ok()?;
        let name = b[2..2 + NAME].get(..b[1].into()).filter(|_| b[0] == VERSION)?;
        let mut sealed = [0; SEALED];
        sealed.copy_from_slice(&b[2 + NAME..]);
        Some(Self { name: clean(name), sealed })
    }
}

/// What the screens call a keyboard by.
fn id(a: Address) -> u64 {
    a.bytes.iter().rev().fold(u64::from(a.random), |n, b| n << 8 | u64::from(*b))
}

fn bars(signal: i8) -> u8 {
    [-88, -77, -67, -57].iter().filter(|least| signal >= **least).count() as u8
}

const fn fault(t: Trouble) -> Fault {
    match t {
        Trouble::Gone => Fault::Gone,
        Trouble::TooOld => Fault::TooOld,
        Trouble::Passkey => Fault::Passkey,
        Trouble::Forgotten => Fault::Forgotten,
        Trouble::NoKeyboard => Fault::NoKeyboard,
        Trouble::Refused => Fault::Refused,
    }
}

/// What the radio should know of the device.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Now {
    pub ms: u64,
    /// The page of the keyboards is on the screen.
    pub watched: bool,
    /// The last key or touch, ms.
    pub used: u64,
    pub plugged: bool,
}

/// What came of it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Outcome {
    /// The screen may show something else now.
    pub changed: bool,
    /// The keyboard that was connected has to wait, as the radio rests.
    pub rests: bool,
}

/// See the [module's](self) description.
pub struct Keyboards<F: NorFlash> {
    /// `None`: nothing outlives a restart.
    store: Option<Drawer<F>>,
    /// Somebody has a radio.
    open: bool,
    records: [Option<Record>; MAX_BONDS],
    /// The same, opened. Nothing is in here before the first unlocking.
    bonds: Bonds,
    had_keys: bool,
    /// Ours. A new one once all are forgotten, so that nobody knows us again.
    own: Option<Address>,
    /// The radio still goes by the old one.
    renew: bool,
    phase: Phase,
    /// It has not heard yet which are paired.
    untold: bool,
    ask: Option<Order>,
    looks: bool,
    /// It has looked since the page was opened.
    looked: bool,
    found: [Option<Found>; FOUND],
    connected: Option<Address>,
    lost_at: Option<u64>,
    trouble: Option<(Address, Fault)>,
    pairing: Option<(Found, Step)>,
    /// The owner wants it without a passkey.
    agreed: bool,
    tired: bool,
    /// It did not start. Nobody tries again before the owner does something.
    broken: bool,
    watched: bool,
    ms: u64,
    due: Option<u64>,
    changed: bool,
    failed: bool,
}

impl<F: NorFlash> Keyboards<F> {
    pub(crate) const fn new() -> Self {
        Self {
            store: None,
            open: false,
            records: [None; MAX_BONDS],
            bonds: [None; MAX_BONDS],
            had_keys: false,
            own: None,
            renew: false,
            phase: Phase::Off,
            untold: false,
            ask: None,
            looks: false,
            looked: false,
            found: [None; FOUND],
            connected: None,
            lost_at: None,
            trouble: None,
            pairing: None,
            agreed: false,
            tired: false,
            broken: false,
            watched: false,
            ms: 0,
            due: None,
            changed: false,
            failed: false,
        }
    }

    pub(crate) fn open(&mut self, flash: F) -> Result<(), Error<F>> {
        self.open = true;
        let mut store = Drawer::mount(flash)?;
        let mut buf = [0; 256];
        for (place, r) in self.records.iter_mut().enumerate() {
            // One that is damaged has to be paired again.
            *r = store.get(place as u16 + 1, &mut buf).and_then(Record::decode);
        }
        self.own = store.get(OWN, &mut buf).and_then(|b| b.try_into().ok()).map(Address::fixed);
        self.store = Some(store);
        Ok(())
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    /// True once if something could not be written down.
    pub(crate) fn not_kept(&mut self) -> bool {
        core::mem::take(&mut self.failed)
    }

    /// When [`exchange`](Self::exchange) should come again at the latest.
    pub(crate) fn due(&self) -> Option<u64> {
        self.due
    }

    fn write(&mut self, place: usize) {
        let Some(store) = &mut self.store else { return };
        let key = place as u16 + 1;
        let done = match self.records.get(place).copied().flatten() {
            Some(r) => store.put(key, &r.encode()).map(drop),
            None => store.remove(key),
        };
        self.failed |= done.is_err();
    }

    /// The keys are there for the first time.
    fn unseal(&mut self, sealer: &Sealer<'_>) {
        for place in 0..MAX_BONDS {
            let Some(r) = self.records[place] else { continue };
            self.bonds[place] = r.open(sealer);
            if self.bonds[place].is_none() {
                // The lock was made anew since: nobody can ever open it.
                self.records[place] = None;
                self.write(place);
            }
        }
        self.changed = true;
    }

    /// Carries orders to the radio and its answers back. Call it after each
    /// event. `on`: the owner wants Bluetooth. `sealer` is there from the first
    /// unlocking on.
    pub(crate) fn exchange<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        on: bool,
        now: Now,
        sealer: Option<&Sealer<'_>>,
        dice: &mut Dice,
    ) -> Outcome {
        self.ms = now.ms;
        if let Some(s) = sealer
            && !core::mem::replace(&mut self.had_keys, true)
        {
            self.unseal(s);
        }
        let mut out = Outcome::default();
        while let Ok(n) = line.news.try_receive() {
            out.rests |= self.hear(n, sealer, dice);
        }
        if now.watched != core::mem::replace(&mut self.watched, now.watched) {
            if now.watched {
                (self.broken, self.looked) = (false, false);
            } else {
                // The question went with the page, also if the device was locked.
                self.end_pairing();
                self.stop_looking();
                self.found = [None; FOUND];
            }
        }
        self.broken &= on;
        let paired = self.bonds.iter().any(Option::is_some);
        let wanted = on && self.had_keys && !self.broken && (now.watched || paired);
        let tired = wanted && !now.plugged && now.ms >= now.used.saturating_add(TIRED_MS);
        self.changed |= core::mem::replace(&mut self.tired, tired) != tired;
        self.due = (wanted && !tired && !now.plugged).then(|| now.used.saturating_add(TIRED_MS));
        if !self.steer(line, wanted && !tired && !self.renew, dice) {
            self.due = Some(now.ms + AGAIN_MS);
        }
        out.changed = core::mem::take(&mut self.changed);
        out
    }

    /// Sends what the radio does not know yet. False if there was no room.
    fn steer<M: RawMutex>(&mut self, line: &Line<M>, wanted: bool, dice: &mut Dice) -> bool {
        match self.phase {
            Phase::Off => {
                if core::mem::take(&mut self.renew) {
                    // At once again, with another address.
                    return false;
                }
                if !wanted {
                    self.ask = None;
                    return true;
                }
                let own = self.own(dice);
                if line.orders.try_send(Order::On { own, bonds: self.bonds }).is_err() {
                    return false;
                }
                (self.phase, self.untold, self.changed) = (Phase::Starting, false, true);
            }
            Phase::Stopping => return true,
            _ if !wanted => {
                if line.orders.try_send(Order::Off).is_err() {
                    return false;
                }
                self.phase = Phase::Stopping;
                self.forget_session();
                return true;
            }
            _ => {}
        }
        if self.untold {
            if line.orders.try_send(Order::Bonds(self.bonds)).is_err() {
                return false;
            }
            self.untold = false;
        }
        if self.ask.is_some() && line.orders.is_full() {
            return false;
        }
        if let Some(o) = self.ask.take() {
            _ = line.orders.try_send(o);
        }
        true
    }

    /// Nothing of what the radio was doing goes on.
    fn forget_session(&mut self) {
        (self.connected, self.looks, self.ask, self.changed) = (None, false, None, true);
        // One that waits for an answer would wait for ever.
        self.step(Step::Failed(Fault::Gone));
    }

    fn own(&mut self, dice: &mut Dice) -> Address {
        if let Some(own) = self.own {
            return own;
        }
        let mut bytes = [0; 6];
        (dice.0)(&mut bytes);
        let own = Address::fixed(bytes);
        self.own = Some(own);
        if let Some(store) = &mut self.store {
            self.failed |= store.put(OWN, &own.bytes).is_err();
        }
        own
    }

    /// True if a keyboard was connected until now and has to wait.
    fn hear(&mut self, news: News, sealer: Option<&Sealer<'_>>, dice: &mut Dice) -> bool {
        self.changed = true;
        if let News::Off(well) = news {
            self.forget_session();
            (self.phase, self.broken) = (Phase::Off, !well);
            return false;
        }
        if matches!(self.phase, Phase::Off | Phase::Stopping) {
            return false;
        }
        match news {
            News::On => self.phase = Phase::On,
            News::Rests => {
                self.phase = Phase::Rests;
                return self.lost_at.take().is_some_and(|t| self.ms.saturating_sub(t) < JUST_NOW_MS);
            }
            News::Seen(list) if self.watched => self.found = list,
            News::Looked => (self.looks, self.looked) = (false, true),
            News::Passkey(n) => self.step(Step::Passkey(n)),
            News::Unchecked => self.step(Step::Unchecked),
            News::Failed(t) => self.step(Step::Failed(fault(t))),
            News::Paired(b) => self.keep(&b, sealer, dice),
            News::Back(a) => (self.connected, self.trouble) = (Some(a), None),
            News::Unusable(a, t) => self.trouble = Some((a, fault(t))),
            News::Lost => {
                if self.connected.take().is_some() {
                    self.lost_at = Some(self.ms);
                }
            }
            News::Seen(_) | News::Off(_) => {}
        }
        false
    }

    /// The pairing goes on, if there still is one.
    fn step(&mut self, to: Step) {
        if let Some((_, step)) = &mut self.pairing
            && !matches!(step, Step::Failed(_) | Step::Done)
        {
            *step = to;
        }
    }

    fn keep(&mut self, b: &Bond, sealer: Option<&Sealer<'_>>, dice: &mut Dice) {
        // Whatever happens, the radio keeps only what is in the list.
        self.untold = true;
        let wanted = matches!(self.pairing, Some((_, Step::Calls | Step::Passkey(_) | Step::Unchecked)));
        // Without a passkey the owner has to have said so.
        if !wanted || !b.checked && !self.agreed {
            return self.step(Step::Failed(Fault::Refused));
        }
        let same = self.bonds.iter().position(|o| o.is_some_and(|o| o.address == b.address));
        let place = same.or_else(|| self.bonds.iter().position(Option::is_none));
        let Some(place) = place else { return self.step(Step::Failed(Fault::Full)) };
        let Some(record) = sealer.and_then(|s| Record::new(b, s, dice)) else {
            return self.step(Step::Failed(Fault::Refused));
        };
        (self.bonds[place], self.records[place]) = (Some(*b), Some(record));
        self.write(place);
        (self.connected, self.trouble) = (Some(b.address), None);
        self.step(Step::Done);
    }

    // -- the screens ------------------------------------------------------------

    fn unpaired(&self) -> impl Iterator<Item = &Found> {
        self.found.iter().flatten().filter(|f| !self.bonds.iter().flatten().any(|b| b.address == f.address))
    }

    /// The paired ones, and behind them the others.
    pub(crate) fn count(&self) -> usize {
        self.bonds.iter().flatten().count() + self.unpaired().count()
    }

    pub(crate) fn keyboard(&self, i: usize, words: &Strings) -> Option<Keyboard> {
        let say = |w: Word| -> Str<48> { words.keyboard_says[w as usize].into() };
        let name = |n: &Name| -> Str<32> {
            if n.trim().is_empty() { words.keyboard_says[Word::Unnamed as usize] } else { n.as_str() }.into()
        };
        let paired = self.bonds.iter().flatten().count();
        if let Some(b) = self.bonds.iter().flatten().nth(i) {
            let connected = self.connected == Some(b.address);
            let state = match self.trouble.filter(|t| t.0 == b.address) {
                _ if connected && b.checked => say(Word::Connected),
                _ if connected => say(Word::ConnectedUnchecked),
                Some((_, t)) => words.keyboard_troubles[t as usize][0].into(),
                None => say(Word::Paired),
            };
            let again = self.is_strange(b);
            let (id, name) = (id(b.address), name(&b.name));
            return Some(Keyboard { id, name, state, paired: true, again, connected, bars: 0 });
        }
        let f = self.unpaired().nth(i.checked_sub(paired)?)?;
        Some(Keyboard {
            id: id(f.address),
            name: name(&f.name),
            state: say(Word::Found),
            bars: bars(f.signal),
            paired: false,
            again: false,
            connected: false,
        })
    }

    /// For the page of all radios, while Bluetooth is on.
    pub(crate) fn detail(&self, words: &Strings) -> Str<48> {
        let with = self.bonds.iter().flatten().find(|b| Some(b.address) == self.connected);
        let word = match self.phase {
            _ if self.broken => Word::Broken,
            _ if self.tired => Word::Tired,
            _ if let Some(b) = with => {
                return if b.name.trim().is_empty() { words.keyboard_says[Word::Connected as usize] } else { &b.name }
                    .into();
            }
            Phase::Rests => Word::Rests,
            Phase::Starting => Word::Starting,
            _ if self.looks => Word::Looking,
            _ if self.bonds.iter().any(Option::is_some) => Word::Waits,
            _ => Word::NonePaired,
        };
        words.keyboard_says[word as usize].into()
    }

    pub(crate) fn search(&self) -> Search {
        match self.phase {
            _ if self.looks => Search::Looks,
            // One keyboard at a time.
            Phase::Starting | Phase::On if self.connected.is_none() => {
                if self.looked {
                    Search::Done
                } else {
                    Search::Never
                }
            }
            _ => Search::Cannot,
        }
    }

    pub(crate) fn look(&mut self) {
        if matches!(self.search(), Search::Never | Search::Done) {
            (self.looks, self.found, self.changed) = (true, [None; FOUND], true);
            self.ask = Some(Order::Look);
        }
    }

    fn stop_looking(&mut self) {
        if core::mem::take(&mut self.looks) {
            self.changed = true;
            self.ask.get_or_insert(Order::Calm);
        }
    }

    /// It said that it does not know us.
    fn is_strange(&self, b: &Bond) -> bool {
        self.trouble == Some((b.address, Fault::Forgotten)) && self.connected != Some(b.address)
    }

    /// One that was found, or one of ours that does not know us any more. What
    /// is kept of that one stays until it is paired.
    pub(crate) fn pair(&mut self, which: u64) {
        let strange = self.bonds.iter().flatten().find(|b| id(b.address) == which && self.is_strange(b));
        let f = match strange {
            // Its address of today is not known.
            Some(b) if b.identity.is_some() => return self.look(),
            Some(b) => Found { address: b.address, name: b.name, signal: 0 },
            None => match self.unpaired().find(|f| id(f.address) == which) {
                Some(f) => *f,
                None => return,
            },
        };
        let known = strange.is_some();
        (self.agreed, self.changed) = (false, true);
        if !known && self.bonds.iter().all(Option::is_some) {
            self.pairing = Some((f, Step::Failed(Fault::Full)));
            return;
        }
        (self.pairing, self.looks) = (Some((f, Step::Calls)), false);
        self.ask = Some(Order::Pair(f));
    }

    pub(crate) fn pairing(&self, words: &Strings) -> Option<(Str<32>, Step)> {
        self.pairing.map(|(f, step)| {
            let unnamed = words.keyboard_says[Word::Unnamed as usize];
            (if f.name.trim().is_empty() { unnamed } else { &f.name }.into(), step)
        })
    }

    /// Goes on without a passkey, as the owner was asked and wants it.
    pub(crate) fn agree(&mut self) {
        if let Some((_, step @ Step::Unchecked)) = &mut self.pairing {
            *step = Step::Calls;
            (self.agreed, self.changed) = (true, true);
            self.ask = Some(Order::Answer(true));
        }
    }

    /// The owner has seen how it ended, or does not want it to go on.
    pub(crate) fn end_pairing(&mut self) {
        if let Some((_, step)) = self.pairing.take() {
            if !matches!(step, Step::Done | Step::Failed(_)) {
                self.ask = Some(Order::Cancel);
            }
            (self.agreed, self.changed) = (false, true);
        }
    }

    pub(crate) fn forget(&mut self, which: u64) {
        let Some(place) = self.bonds.iter().position(|b| b.is_some_and(|b| id(b.address) == which)) else { return };
        let gone = self.bonds[place].take().map(|b| b.address);
        self.records[place] = None;
        self.write(place);
        if self.connected == gone {
            self.connected = None;
        }
        (self.trouble, self.untold, self.changed) = (None, true, true);
        if self.bonds.iter().all(Option::is_none) {
            (self.own, self.renew) = (None, self.phase != Phase::Off);
            if let Some(store) = &mut self.store {
                self.failed |= store.remove(OWN).is_err();
            }
        }
    }
}
