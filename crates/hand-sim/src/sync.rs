//! The sync with a computer, over a port of this PC in place of the cable, for
//! the real `handsync`.

use crate::card::Card;
use crate::flash::Flash;
use embassy_futures::join::join3;
use embedded_io_adapters::tokio_1::FromTokio;
use hand_fs::Volume;
use hand_system::incoming::Desk;
use hand_system::put::{Cards, Failed, Memory as Room};
use hand_system::sealing;
use hand_system::sync::{Memory, Session, Shared};
use std::cell::{Cell, RefCell};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::runtime::{Builder, Runtime};

/// The card, while the dock works, and how many there were before it.
type Slot = Rc<RefCell<(Option<Volume<'static, Card>>, u32)>>;

struct Lent(Slot, Option<u32>);

impl Cards for Lent {
    type Device = Card;

    #[allow(clippy::await_holding_refcell_ref, reason = "this card is always ready, so nothing happens in between")]
    async fn with<T>(&mut self, f: impl AsyncFnOnce(&mut Volume<'_, Card>) -> Result<T, Failed>) -> Result<T, Failed> {
        let (card, now) = &mut *self.0.borrow_mut();
        if self.1.get_or_insert(*now) != now {
            return Err(Failed::NoCard);
        }
        f(card.as_mut().ok_or(Failed::NoCard)?).await
    }
}

/// The task that is one of its own on the device. Here it goes on whenever
/// the simulator has nothing else to do.
pub struct Dock {
    at: SocketAddr,
    shared: &'static Shared<'static, Flash>,
    runtime: Runtime,
    slot: Slot,
    desk: &'static Desk,
    /// There is a new file on the card.
    arrived: Rc<Cell<bool>>,
    /// How long the next computer may say nothing, if not as long as usual.
    patience: Rc<Cell<Option<Duration>>>,
    task: Pin<Box<dyn Future<Output = ()>>>,
}

impl Dock {
    /// Listens on this port of the PC, or for 0 on any that is free. Nobody
    /// else in the network can reach it.
    ///
    /// # Errors
    /// If the PC does not give the port away.
    pub fn new(port: u16, mut session: Session<'static, Flash>) -> io::Result<Self> {
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let net = runtime.block_on(TcpListener::bind((Ipv4Addr::LOCALHOST, port)))?;
        let (at, shared) = (net.local_addr()?, session.shared());
        let slot = Slot::default();
        let to = slot.clone();
        let arrived = Rc::new(Cell::new(false));
        let tells = arrived.clone();
        let patience = Rc::new(Cell::new(None::<Duration>));
        let new = patience.clone();
        let desk: &'static Desk = Box::leak(Box::new(Desk::new()));
        session.files = Some(desk);
        let sealer: &'static sealing::Desk = Box::leak(Box::new(sealing::Desk::new()));
        session.sealer = Some(sealer);
        let sessions = async move {
            let mut memory = Box::new(Memory::NEW);
            // Whoever comes meanwhile waits for the end of this one.
            loop {
                let Ok((line, _)) = net.accept().await else { continue };
                _ = line.set_nodelay(true);
                if let Some(time) = new.get() {
                    session.patience = embassy_time::Duration::from_millis(time.as_millis() as u64);
                }
                _ = session.serve(FromTokio::new(line), &mut memory).await;
            }
        };
        let task = Box::pin(async move {
            let mut room = Box::new(Room::new());
            let files = desk.keep(|| Lent(to.clone(), None), &mut room, || tells.set(true));
            join3(sessions, files, sealer.keep(|| ())).await;
        });
        Ok(Self { at, shared, runtime, slot, desk, arrived, patience, task })
    }

    /// What `handsync pair` wants to know.
    #[must_use]
    pub fn address(&self) -> SocketAddr {
        self.at
    }

    /// For a test that has less time than the device.
    pub fn wait_only(&mut self, time: Duration) {
        self.patience.set(Some(time));
    }

    /// There is another card in the slot, or none.
    pub fn new_card(&mut self) {
        self.slot.borrow_mut().1 += 1;
    }

    /// Whether a computer is sending a file.
    #[must_use]
    pub fn takes_a_file(&self) -> bool {
        self.desk.takes_a_file()
    }

    /// Whether there is a new file since the last call.
    pub fn take_arrived(&mut self) -> bool {
        self.arrived.take()
    }

    /// Lets the task work, and gives it the card for that long. True if there
    /// is something new to see.
    pub fn carry(&mut self, card: &mut Option<Volume<'static, Card>>) -> bool {
        self.slot.borrow_mut().0 = card.take();
        let task = &mut self.task;
        self.runtime.block_on(async { _ = tokio::time::timeout(Duration::from_millis(1), task).await });
        *card = self.slot.borrow_mut().0.take();
        self.shared.take_news()
    }
}
