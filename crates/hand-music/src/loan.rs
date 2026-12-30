//! The recorder's turn with the memory for bytes.
//!
//! Nobody plays and records at once, and PSRAM is short. So the ring that a song's bytes wait in has one owner at a
//! time: the player, or whoever holds the [`Loan`]. The [`Reader`](crate::Reader) gives it away and takes it back,
//! between two steps, for it knows where the song is: it pauses, and lays the same place out again afterwards.

use embassy_sync::blocking_mutex::raw::RawMutex;

use crate::Deck;
use crate::engine::Stream;

/// Whose turn it is. The ring itself goes along.
pub(crate) enum Turn<'d> {
    /// The ring is in the [`Deck`].
    Player,
    /// Somebody else wants it.
    Asked,
    /// It waits for them.
    Ready(Stream<'d>),
    /// They have it.
    Lent,
    /// It waits for the reader.
    Back(Stream<'d>),
}

/// Memory of the player's for somebody else, until this is dropped. Meanwhile nothing plays.
pub struct Loan<'d, M: RawMutex> {
    deck: &'d Deck<'d, M>,
    stream: Option<Stream<'d>>,
}

impl<'d, M: RawMutex> Deck<'d, M> {
    /// Asks for the player's memory. `None` if somebody has it already.
    pub fn lend(&'d self) -> Option<Loan<'d, M>> {
        let free = self.turn(|t| {
            *t = match core::mem::replace(t, Turn::Lent) {
                Turn::Player => Turn::Asked,
                Turn::Back(s) => Turn::Ready(s),
                other => {
                    *t = other;
                    return false;
                }
            };
            true
        });
        if !free {
            return None;
        }
        self.lent.signal(());
        self.card_wake.signal(());
        Some(Loan { deck: self, stream: None })
    }

    /// Somebody else has the memory, or will soon.
    pub(crate) fn is_lent(&self) -> bool {
        self.turn(|t| !matches!(t, Turn::Player | Turn::Back(_)))
    }

    pub(crate) fn turn<R>(&self, f: impl FnOnce(&mut Turn<'d>) -> R) -> R {
        self.turn.lock(|t| f(&mut t.borrow_mut()))
    }
}

impl<M: RawMutex> Loan<'_, M> {
    /// The memory, [`STREAM`](crate::STREAM) bytes with whatever was in them. Waits until the reader has done a step.
    pub async fn memory(&mut self) -> &mut [u8] {
        while self.stream.is_none() {
            self.stream = self.deck.turn(|t| match core::mem::replace(t, Turn::Lent) {
                Turn::Ready(s) => Some(s),
                other => {
                    *t = other;
                    None
                }
            });
            if self.stream.is_none() {
                self.deck.lent.wait().await;
            }
        }
        self.stream.as_mut().map_or(&mut [], |s| s.ring.lend())
    }
}

impl<M: RawMutex> Drop for Loan<'_, M> {
    fn drop(&mut self) {
        let ours = self.stream.take();
        self.deck.turn(|t| {
            *t = match (core::mem::replace(t, Turn::Player), ours) {
                (Turn::Ready(s), _) | (_, Some(s)) => Turn::Back(s),
                // It was not given away yet.
                (_, None) => Turn::Player,
            }
        });
        self.deck.card_wake.signal(());
    }
}
