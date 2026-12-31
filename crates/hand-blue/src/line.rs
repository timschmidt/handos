//! Between the interface and the radio.

use crate::bond::{Address, Bond, MAX_BONDS, Name};
use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_sync::channel::Channel;
use hand_hid::Change;

/// As many as one list shows: the strongest.
pub const FOUND: usize = 8;

pub type Bonds = [Option<Bond>; MAX_BONDS];

pub enum Order {
    /// Switch the controller on, and wait for the keyboards that are paired.
    On { own: Address, bonds: Bonds },
    /// Switch it off, and tell [`News::Off`].
    Off,
    /// Look for keyboards for a limited time.
    Look,
    /// Enough of that.
    Calm,
    /// Pair with one that was found.
    Pair(Found),
    /// Whether to go on without a passkey, see [`News::Unchecked`].
    Answer(bool),
    /// Do not pair after all.
    Cancel,
    /// These are paired now. If the one that is connected is not among them, it
    /// goes.
    Bonds(Bonds),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Found {
    pub address: Address,
    pub name: Name,
    pub signal: i8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trouble {
    /// It did not answer, or went away.
    Gone,
    /// It cannot do LE Secure Connections.
    TooOld,
    /// The passkey was wrong, or came too late.
    Passkey,
    /// It knows nothing of a pairing any more.
    Forgotten,
    /// It has no keys that we understand.
    NoKeyboard,
    /// It did not want to be paired, or something else went wrong.
    Refused,
}

#[derive(Clone, Copy, Debug)]
#[allow(clippy::large_enum_variant, reason = "there is no heap, and few of them at a time")]
pub enum News {
    /// The controller runs.
    On,
    /// It does not, and nothing is connected: because of the order, or because
    /// it could not be started or kept running (`false`).
    Off(bool),
    /// It stopped for a while, as somebody else needs its memory, or could not
    /// start for that. [`News::On`] follows by itself.
    Rests,
    Seen([Option<Found>; FOUND]),
    /// The time for looking is over.
    Looked,
    /// To be typed on the keyboard, with Enter. Six digits.
    Passkey(u32),
    /// Encrypted, but it cannot be told whether somebody stands in between:
    /// wants an [`Order::Answer`].
    Unchecked,
    /// Paired and ready: keep this, and answer with [`Order::Bonds`], or it does
    /// not come back.
    Paired(Bond),
    /// It did not come to that.
    Failed(Trouble),
    /// A paired keyboard has come back and is ready.
    Back(Address),
    /// The paired keyboard could not be used.
    Unusable(Address, Trouble),
    /// The keyboard that was ready is not any more.
    Lost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stroke {
    Key(Change),
    /// The keyboard is gone. Nothing is held any more.
    Release,
}

/// 3 KB.
pub struct Line<M: RawMutex> {
    pub orders: Channel<M, Order, 4>,
    pub news: Channel<M, News, 4>,
    pub keys: Channel<M, Stroke, 32>,
}

impl<M: RawMutex> Line<M> {
    #[must_use]
    pub const fn new() -> Self {
        Self { orders: Channel::new(), news: Channel::new(), keys: Channel::new() }
    }
}

impl<M: RawMutex> Default for Line<M> {
    fn default() -> Self {
        Self::new()
    }
}
