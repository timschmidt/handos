//! A device with a card, and a computer at its cable.

use embassy_futures::join::join;
use hand_fs::BlockDevice;
use hand_usb::fake::{Computer, cable, rest};
use hand_usb::scsi::Unit;
use hand_usb::watch::Limits;
use hand_usb::{End, Identity, Look, Outside, Progress, Summary, lend};
use std::cell::{Cell, RefCell};

pub const ID: Identity<'_> =
    Identity { vendor: 0x1209, product: 1, maker: "HandOS", name: "HandOS card", serial: "0123456789AB" };

/// What a hand does to the device. Each look takes a quarter of a second.
pub struct Hand {
    pub has_power: Cell<bool>,
    pub end: Cell<Option<End>>,
    now: Cell<u64>,
    pub seen: RefCell<Vec<Progress>>,
}

impl Outside for &Hand {
    async fn look(&mut self, p: &Progress) -> Look {
        rest(40).await;
        self.now.set(self.now.get() + 250);
        let mut seen = self.seen.borrow_mut();
        if seen.last() != Some(p) {
            seen.push(*p);
        }
        Look { now: self.now.get(), has_power: self.has_power.get(), end: self.end.get() }
    }
}

/// Lends the card to a computer that does `f`. If the drive is not over after
/// that, its owner ends it.
pub fn lent<T, D: BlockDevice>(
    card: D,
    unit: Unit,
    half: usize,
    f: impl AsyncFnOnce(&mut Computer, &Hand) -> T,
) -> (Summary, T) {
    let (controller, mut computer) = cable();
    let hand = Hand { has_power: Cell::new(true), end: Cell::new(None), now: Cell::new(0), seen: RefCell::default() };
    let mut buf = vec![[0xEE; 512]; 2 * half];
    let mut outside = &hand;
    let drive = lend(controller, card, unit, &ID, Limits::USUAL, &mut buf, &mut outside);
    let work = async {
        while !computer.sees() {
            rest(1).await;
        }
        let t = f(&mut computer, &hand).await;
        if hand.end.get().is_none() && hand.has_power.get() && computer.sees() {
            rest(40 * 8).await;
            hand.end.set(Some(End::Asked));
        }
        t
    };
    let (summary, t) = embassy_futures::block_on(join(drive, work));
    assert!(!computer.sees(), "the computer still sees a device");
    (summary, t)
}
