//! A computer that is none at the USB port, which gets the card as a drive:
//! `hand_usb` as on the device, and its other end from `hand_usb::fake`. The USB
//! of the PC has nothing to do with it.

use crate::card::Card;
use embassy_futures::join::join;
use hand_apps::services::Back;
use hand_fs::host::{HostError, block_on};
use hand_fs::{BlockDevice, CacheSlot, MountOptions, Sector, Volume};
use hand_system::lend;
use hand_usb::fake::{Computer, cable, rest};
use hand_usb::scsi::Unit;
use hand_usb::watch::Limits;
use hand_usb::{End, Identity, Look, Outside, Progress, Summary};
use std::cell::{Cell, RefCell};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

const ID: Identity<'_> =
    Identity { vendor: 0x303A, product: 0x4002, maker: "HandOS", name: "HandOS card", serial: "0123456789AB" };

/// What the one at the other end does, until it has had enough.
pub type User = Box<dyn FnOnce(Computer) -> Pin<Box<dyn Future<Output = ()>>>>;

/// Looks at what is on the card, and keeps the drive.
pub fn looks() -> User {
    Box::new(|mut pc| {
        Box::pin(async move {
            if pc.attach().await.is_ok()
                && let Ok(drive) = pc.drive().await
            {
                let mut cache = [CacheSlot::EMPTY; 8];
                _ = Volume::mount(drive, &mut cache, MountOptions { read_only: true, ..MountOptions::default() }).await;
            }
            while pc.sees() {
                rest(1).await;
            }
        })
    })
}

/// Only a charger is there.
pub fn nobody() -> User {
    Box::new(|_| Box::pin(async {}))
}

/// The card, which comes back when it is over.
struct Slot(Rc<RefCell<Card>>);

impl BlockDevice for Slot {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        block_on(self.0.borrow_mut().read(lba, buf))
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        block_on(self.0.borrow_mut().write(lba, buf))
    }
    async fn sync(&mut self) -> Result<(), HostError> {
        block_on(self.0.borrow_mut().sync())
    }
    fn sector_count(&self) -> u32 {
        self.0.borrow().sector_count()
    }
}

/// What the device says to the drive, and hears of it.
#[derive(Default)]
struct Board {
    now: Cell<u64>,
    has_power: Cell<bool>,
    wish: Cell<Option<Back>>,
    progress: Cell<Progress>,
}

struct Window(Rc<Board>);

impl Outside for Window {
    async fn look(&mut self, p: &Progress) -> Look {
        self.0.progress.set(*p);
        let until = self.0.now.get() + 250;
        while self.0.now.get() < until {
            rest(1).await;
        }
        let end = self.0.wish.get().map(lend::end);
        Look { now: self.0.now.get(), has_power: self.0.has_power.get(), end }
    }
}

/// The card is with the computer.
pub struct Lending {
    session: Pin<Box<dyn Future<Output = Summary>>>,
    card: Rc<RefCell<Card>>,
    board: Rc<Board>,
}

impl Lending {
    pub fn new(card: Card, user: User) -> Self {
        let unit = Unit::new(card.sector_count(), false);
        let (card, board) = (Rc::new(RefCell::new(card)), Rc::<Board>::default());
        let (slot, mut window) = (Slot(card.clone()), Window(board.clone()));
        let session = Box::pin(async move {
            let (controller, computer) = cable();
            let mut buf = vec![[0; 512]; 16];
            let drive = hand_usb::lend(controller, slot, unit, &ID, Limits::USUAL, &mut buf, &mut window);
            join(drive, user(computer)).await.0
        });
        Self { session, card, board }
    }

    /// Both go on for a moment. At the end, how it was.
    pub fn step(&mut self, now: u64, has_power: bool, wish: Option<Back>) -> Option<Summary> {
        self.board.now.set(now);
        self.board.has_power.set(has_power);
        self.board.wish.set(wish);
        for _ in 0..400 {
            if let Poll::Ready(s) = self.session.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                return Some(s);
            }
        }
        None
    }

    #[must_use]
    pub fn progress(&self) -> Progress {
        self.board.progress.get()
    }

    /// After the end.
    ///
    /// # Panics
    /// Before it.
    #[must_use]
    pub fn into_card(self) -> Card {
        drop(self.session);
        Rc::into_inner(self.card).expect("somebody still has the card").into_inner()
    }
}

/// Whether the card was given back in good order.
#[must_use]
pub fn is_ejected(s: &Summary) -> bool {
    s.end == End::Ejected
}
