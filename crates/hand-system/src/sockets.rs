//! The connections of SSH on the network stack of the firmware.

use crate::online::Online;
use crate::ssh::Dial;
use embassy_net::tcp::{TcpReader, TcpSocket, TcpWriter};
use embassy_net::{Stack, dns::DnsQueryType};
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

/// One connection at a time, in one socket that is used again and again.
pub struct Sockets<'a, M: RawMutex> {
    stack: Stack<'a>,
    online: &'a Online<M>,
    socket: TcpSocket<'a>,
    /// So long nobody may answer to what was sent. If our own network goes, the
    /// stack closes the socket much sooner, since its address goes too.
    pub patience: Duration,
}

impl<'a, M: RawMutex> Sockets<'a, M> {
    pub fn new(stack: Stack<'a>, online: &'a Online<M>, buffers: &'a mut Buffers) -> Self {
        let socket = TcpSocket::new(stack, &mut buffers.from, &mut buffers.to);
        Self { stack, online, socket, patience: Duration::from_secs(30) }
    }
}

impl<M: RawMutex> Dial for Sockets<'_, M> {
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
        if !self.online.is_up() {
            return None;
        }
        let found = with_timeout(REACH, self.stack.dns_query(address, DnsQueryType::A)).await.ok()?.ok()?;
        let to = *found.first()?;
        // A key press must not wait for the answer to the one before.
        self.socket.set_nagle_enabled(false);
        self.socket.set_timeout(Some(self.patience));
        // The stack counts silence also while nobody has anything to say, for
        // example while the owner compares the key of a host.
        self.socket.set_keep_alive(Some(self.patience / 3));
        with_timeout(REACH, self.socket.connect((to, port))).await.ok()?.ok()?;
        Some(self.socket.split())
    }

    fn close(&mut self) {
        self.socket.close();
    }
}
