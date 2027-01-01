//! The connections of SSH and of the messages on the network stacks of the
//! firmware.

use crate::ssh::Dial;
use crate::tunnel::Ways;
use crate::vpn::line::Side;
use crate::wire::{Wire, carry};
use core::cell::Cell;
use core::future::{pending, poll_fn};
use core::task::Poll;
use embassy_futures::select::select3;
use embassy_net::tcp::{TcpReader, TcpSocket, TcpWriter};
use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_time::{Duration, with_timeout};

/// How long a name, and then an address, may be silent before it counts as out
/// of reach.
const REACH: Duration = Duration::from_secs(15);
/// The one before has so long to say that it is closed.
const PARTING: Duration = Duration::from_millis(200);

/// What a socket works in, 6 KB. For PSRAM.
pub struct Buffers {
    from: [u8; 4096],
    to: [u8; 2048],
}

impl Default for Buffers {
    fn default() -> Self {
        Self::new()
    }
}

impl Buffers {
    #[must_use]
    pub const fn new() -> Self {
        Self { from: [0; 4096], to: [0; 2048] }
    }
}

/// So long nobody may answer to what was sent. If our own network goes, the
/// stack closes the socket much sooner, since its address goes too; but not in
/// the tunnel, where the address stays, and the next network may come in time.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// Opens the connections that the other end of `wire` wants, one at a time, for
/// ever. A socket belongs to one stack; so if another one leads to where the
/// next connection goes, it is made anew there.
pub async fn serve<W: RawMutex, M: RawMutex>(
    wire: &Wire<W>,
    ways: Ways<'_, M>,
    buffers: &mut Buffers,
    patience: Duration,
) -> ! {
    let mut side = Side::Near;
    loop {
        let (number, wanted) = (ways.line.number(), Cell::new(side));
        let socket = TcpSocket::new(ways.stack(side), &mut buffers.from, &mut buffers.to);
        let mut dial = Sockets { ways, side, wanted: &wanted, socket, patience };
        let turned = poll_fn(|_| if wanted.get() == side { Poll::Pending } else { Poll::Ready(()) });
        // With a tunnel switched on or off, what is open has gone by the wrong way.
        select3(carry(wire, &mut dial), turned, ways.line.changed(number)).await;
        side = wanted.get();
        drop(dial);
        wire.cut();
    }
}

/// One connection at a time, in one socket that is used again and again.
struct Sockets<'a, 'w, M: RawMutex> {
    ways: Ways<'a, M>,
    side: Side,
    /// The stack that is needed instead.
    wanted: &'w Cell<Side>,
    socket: TcpSocket<'w>,
    patience: Duration,
}

impl<M: RawMutex> Dial for Sockets<'_, '_, M> {
    type Reader<'s>
        = TcpReader<'s>
    where
        Self: 's;
    type Writer<'s>
        = TcpWriter<'s>
    where
        Self: 's;

    async fn dial(&mut self, address: &str, port: u16) -> Option<(TcpReader<'_>, TcpWriter<'_>)> {
        _ = with_timeout(PARTING, self.socket.flush()).await;
        self.socket.abort();
        if !self.ways.open.is_up() {
            return None;
        }
        let to = with_timeout(REACH, self.ways.find(address)).await.ok()??;
        let side = self.ways.line.side(to.octets())?;
        if side != self.side {
            self.wanted.set(side);
            // Dropped now, and called again with the other one.
            pending::<()>().await;
        }
        // A key press must not wait for the answer to the one before.
        self.socket.set_nagle_enabled(false);
        self.socket.set_timeout(Some(self.patience));
        // The stack counts silence also while nobody has anything to say, for
        // example while the owner compares the key of a host.
        self.socket.set_keep_alive(Some(self.patience / 3));
        with_timeout(REACH, self.socket.connect((to, port))).await.ok()?.ok()?;
        Some(self.socket.split())
    }

    async fn find(&mut self, name: &str) -> Option<[u8; 4]> {
        if !self.ways.open.is_up() {
            return None;
        }
        Some(with_timeout(REACH, self.ways.find(name)).await.ok()??.octets())
    }

    fn close(&mut self) {
        self.socket.close();
    }
}
