//! A connection inside another one, for hosts that are reached through a jump host.
//!
//! Open a [`Tunnel`](crate::Open::Tunnel) on the connection to the jump host, make a [`Link`], and
//! give [`Link::ends`] to a second [`Client`] as its socket. [`Link::relay`] must run at the same
//! time as that client, for example with `embassy_futures::join`. The jump host sees only
//! encrypted data: the second client checks the host key of the far host itself.

use crate::{Client, Error, Event, Time};
use core::cell::Cell;
use core::future::pending;
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::pipe::Pipe;
use embassy_sync::signal::Signal;
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};

/// Two pipes of `N` bytes. A few hundred are enough, the clients have buffers of their own.
pub struct Link<const N: usize> {
    up: Pipe<NoopRawMutex, N>,
    down: Pipe<NoopRawMutex, N>,
    closed: Cell<bool>,
    wake_reader: Signal<NoopRawMutex, ()>,
    wake_writer: Signal<NoopRawMutex, ()>,
}

impl<const N: usize> Default for Link<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// Tells the inner client that nothing more comes, however [`Link::relay`] ends.
struct CloseOnDrop<'l, const N: usize>(&'l Link<N>);

impl<const N: usize> Drop for CloseOnDrop<'_, N> {
    fn drop(&mut self) {
        self.0.closed.set(true);
        self.0.wake_reader.signal(());
        self.0.wake_writer.signal(());
    }
}

impl<const N: usize> Link<N> {
    pub const fn new() -> Self {
        Self {
            up: Pipe::new(),
            down: Pipe::new(),
            closed: Cell::new(false),
            wake_reader: Signal::new(),
            wake_writer: Signal::new(),
        }
    }

    /// The socket for the inner client.
    pub fn ends(&self) -> (LinkRead<'_, N>, LinkWrite<'_, N>) {
        (LinkRead(self), LinkWrite(self))
    }

    /// Moves data between the tunnel of `outer` and the inner client, until the tunnel ends.
    pub async fn relay<R: Read, W: Write, T: Time>(&self, outer: &mut Client<'_, R, W, T>) -> Result<(), Error> {
        let _close = CloseOnDrop(self);
        let (mut up, mut up_at, mut up_len) = ([0; 256], 0, 0);
        let (mut down, mut down_at, mut down_len) = ([0; 256], 0, 0);
        let mut ended = None;
        loop {
            if up_at < up_len && ended.is_none() {
                up_at += outer.try_write(&up[up_at..up_len])?;
            }
            if down_at == down_len {
                down_at = 0;
                down_len = outer.try_read(&mut down).0;
                if let (0, Some(r)) = (down_len, ended) {
                    return r;
                }
            }
            let from_inner = async {
                if up_at == up_len && ended.is_none() { self.up.read(&mut up).await } else { pending().await }
            };
            let to_inner = async {
                if down_at < down_len { self.down.write(&down[down_at..down_len]).await } else { pending().await }
            };
            let next = async { if ended.is_none() { outer.next().await } else { pending().await } };
            match select3(from_inner, to_inner, next).await {
                Either3::First(n) => (up_at, up_len) = (0, n),
                Either3::Second(n) => down_at += n,
                Either3::Third(Ok(Event::Eof | Event::Finished)) => ended = Some(Ok(())),
                Either3::Third(Ok(_)) => (),
                Either3::Third(Err(e)) => ended = Some(Err(e)),
            }
        }
    }
}

pub struct LinkRead<'l, const N: usize>(&'l Link<N>);

pub struct LinkWrite<'l, const N: usize>(&'l Link<N>);

impl<const N: usize> ErrorType for LinkRead<'_, N> {
    type Error = ErrorKind;
}

impl<const N: usize> ErrorType for LinkWrite<'_, N> {
    type Error = ErrorKind;
}

impl<const N: usize> Read for LinkRead<'_, N> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
        if !self.0.closed.get()
            && let Either::First(n) = select(self.0.down.read(buf), self.0.wake_reader.wait()).await
        {
            return Ok(n);
        }
        Ok(self.0.down.try_read(buf).unwrap_or(0))
    }
}

impl<const N: usize> Write for LinkWrite<'_, N> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, ErrorKind> {
        if !self.0.closed.get()
            && let Either::First(n) = select(self.0.up.write(buf), self.0.wake_writer.wait()).await
        {
            return Ok(n);
        }
        Err(ErrorKind::BrokenPipe)
    }

    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}
