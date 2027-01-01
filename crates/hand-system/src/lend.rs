//! The card as a USB drive of a computer, as far as the services have to do with
//! it: how far it is, and who wants it to end.
//!
//! It goes like ejecting (see [`care`](crate::care)) until nobody has the card
//! any more. Whoever has the file system gives the card to `hand_usb::lend` then,
//! and asks [`Lend::wish`] meanwhile. Afterwards [`look_over`] says how the card
//! is, and it is used again as one that was just put in.
//!
//! A lock takes the card away from the computer. The other way, to refuse the
//! lock, would leave notes and messages open to whoever passes by, and that is
//! what a lock is for. So that no copy is cut off by a device that only lies
//! there, it does not lock by itself while the computer is at work:
//! `hand_apps::screens::card_reader`.

use hand_apps::services::{Back, Health, Lent};
use hand_fs::{BlockDevice, DirEntry, Error, Volume};

/// Without it the firmware is as if there were nothing of all this.
pub(crate) const BUILT: bool = cfg!(feature = "card-reader");

/// See the [module's](self) description.
#[derive(Default)]
pub struct Lend {
    state: Lent,
    wish: Option<Back>,
    /// Bytes that went over the cable, and when it was fewer, in milliseconds.
    moved: (u64, u64),
}

impl Lend {
    pub(crate) fn state(&self) -> Lent {
        if BUILT { self.state } else { Lent::Rest }
    }

    pub(crate) fn closing(&mut self) {
        *self = Self { state: Lent::Closing, ..Self::default() };
    }

    /// It did not come to it.
    pub(crate) fn stays(&mut self) {
        if BUILT && self.state == Lent::Closing {
            self.state = Lent::Rest;
        }
    }

    /// Nobody of ours has the card any more, and the port is the drive's.
    pub(crate) fn begins(&mut self, ms: u64) {
        (self.state, self.moved) = (Lent::Waiting, (0, ms));
    }

    /// Bytes that the computer has read and written, and whether it is there.
    pub(crate) fn goes(&mut self, read: u64, written: u64, is_used: bool, ms: u64) {
        if !matches!(self.state, Lent::Waiting | Lent::Used { .. }) {
            return;
        }
        let all = read.saturating_add(written);
        if all != self.moved.0 {
            self.moved = (all, ms);
        }
        let kb = |n: u64| u32::try_from(n / 1000).unwrap_or(u32::MAX);
        let quiet = u32::try_from(ms.saturating_sub(self.moved.1) / 1000).unwrap_or(u32::MAX);
        // One that sleeps for a while is still the computer with the card.
        if is_used || self.state != Lent::Waiting {
            self.state = Lent::Used { read: kb(read), written: kb(written), quiet };
        }
    }

    /// Somebody wants the card back. The first reason counts.
    pub(crate) fn end(&mut self, why: Back) {
        if BUILT && matches!(self.state, Lent::Closing | Lent::Waiting | Lent::Used { .. }) {
            self.wish.get_or_insert(why);
            if self.state != Lent::Closing {
                self.state = Lent::Ending;
            }
        }
    }

    /// Why it is to end, if it is.
    #[must_use]
    pub fn wish(&self) -> Option<Back> {
        self.wish
    }

    /// The computer does not see the card any more.
    pub(crate) fn ended(&mut self) {
        self.state = Lent::Ending;
    }

    pub(crate) fn over(&mut self, why: Back, health: Health) {
        *self = Self { state: Lent::Over(why, health), ..Self::default() };
    }
}

/// Folders in each other that [`look_over`] follows.
const DEPTH: usize = 16;

/// How the card is after a computer had it. Nothing is written. If it was not
/// given back in good order, all its folders and files are followed until `stop`
/// says that this takes too long.
pub async fn look_over<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    has_written: bool,
    was_ejected: bool,
    entry: &mut DirEntry,
    mut stop: impl FnMut() -> bool,
) -> Health {
    if !has_written {
        return Health::Same;
    }
    // FAT12 cannot say. Cards of that size are not made any more.
    let is_open = card.was_in_use().await.unwrap_or(true);
    if was_ejected && !is_open {
        return Health::Fine;
    }
    let mut way = [card.root(); DEPTH];
    match card.check(&mut way, entry, &mut |_| stop()).await {
        Err(Error::Io(_)) => Health::Missing,
        Err(_) => Health::Faults,
        Ok(r) if r.problems > 0 => Health::Faults,
        // Every file leads somewhere, but what the computer held back is not there.
        Ok(_) if is_open => Health::Unfinished,
        Ok(_) => Health::Fine,
    }
}

/// The words for the page.
#[cfg(feature = "card-reader")]
#[must_use]
pub fn back(end: hand_usb::End) -> Back {
    use hand_usb::End;
    match end {
        End::Ejected => Back::Ejected,
        End::Asked => Back::Asked,
        End::Locked => Back::Locked,
        End::Nobody => Back::Nobody,
        End::Silent => Back::Silent,
        End::Unplugged => Back::Unplugged,
        End::TimeUp => Back::TimeUp,
        End::Failed => Back::Failed,
    }
}

/// What the drive has to end for.
#[cfg(feature = "card-reader")]
#[must_use]
pub fn end(wish: Back) -> hand_usb::End {
    if wish == Back::Locked { hand_usb::End::Locked } else { hand_usb::End::Asked }
}
