//! Between SSH and the task that has the sockets.
//!
//! A key exchange keeps a processor busy for a good part of a second, and the
//! network stack must not wait for it; nor can its sockets go to another
//! thread. So SSH runs in a thread that has less to say, and gets its
//! connections from [`Wire::far`]; whoever has the sockets runs [`carry`].
//! What passes here is encrypted already, but for the address.

use crate::ssh::{Dial, Ring};
use core::cell::RefCell;
use core::future::poll_fn;
use core::task::Poll;
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::{Mutex, raw::RawMutex};
use embassy_sync::waitqueue::WakerRegistration;
use embassy_time::{Duration, Timer};
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use hand_ui::Str;

/// The last words of a connection that is left have so long to get away.
const GOODBYE: Duration = Duration::from_secs(2);
/// Bytes that are copied at once, while nobody else gets at them.
const PIECE: usize = 512;

/// The two that wait here, each in one task.
#[derive(Clone, Copy)]
enum Side {
    Ssh,
    Net,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// Nobody wants a connection.
    Idle,
    /// SSH waits for one.
    Called,
    Open,
    /// There is none, or not any more.
    Over,
}

struct State {
    stage: Stage,
    /// Counts what SSH has asked for: with another number, whatever was done
    /// for the one before is pointless.
    number: u32,
    address: Str<64>,
    /// 0: only the address of the name is wanted.
    port: u16,
    found: Option<[u8; 4]>,
    up: Ring<2048>,
    down: Ring<4096>,
    wakers: [WakerRegistration; 2],
}

/// See the [module's](self) description. 6 KB, for PSRAM.
pub struct Wire<M: RawMutex>(Mutex<M, RefCell<State>>);

impl<M: RawMutex> Default for Wire<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: RawMutex> Wire<M> {
    #[must_use]
    pub const fn new() -> Self {
        Self(Mutex::new(RefCell::new(State {
            stage: Stage::Idle,
            number: 0,
            address: Str::new(),
            port: 0,
            found: None,
            up: Ring::NEW,
            down: Ring::NEW,
            wakers: [const { WakerRegistration::new() }; 2],
        })))
    }

    /// The end for [`run`](crate::ssh::run).
    pub fn far(&self) -> Far<'_, M> {
        Far(self)
    }

    /// Whoever carried the connection has let it fall.
    #[cfg(feature = "stack")]
    pub(crate) fn cut(&self) {
        self.with(Side::Net, |s| {
            if s.stage == Stage::Open {
                s.stage = Stage::Over;
            }
        });
    }

    /// Changes something, of which the other side has to hear.
    fn with<T>(&self, side: Side, f: impl FnOnce(&mut State) -> T) -> T {
        self.0.lock(|s| {
            let s = &mut *s.borrow_mut();
            let t = f(s);
            s.wakers[1 - side as usize].wake();
            t
        })
    }

    /// Waits until `f` finds something.
    fn wait<T>(&self, side: Side, mut f: impl FnMut(&mut State) -> Option<T>) -> impl Future<Output = T> {
        poll_fn(move |cx| {
            self.0.lock(|s| {
                let s = &mut *s.borrow_mut();
                let Some(t) = f(s) else {
                    s.wakers[side as usize].register(cx.waker());
                    return Poll::Pending;
                };
                s.wakers[1 - side as usize].wake();
                Poll::Ready(t)
            })
        })
    }
}

/// The end of SSH.
pub struct Far<'w, M: RawMutex>(&'w Wire<M>);

/// One direction of a connection.
pub struct Half<'w, M: RawMutex>(&'w Wire<M>);

impl<M: RawMutex> ErrorType for Half<'_, M> {
    type Error = ErrorKind;
}

impl<M: RawMutex> Read for Half<'_, M> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
        let piece = buf.len().min(PIECE);
        let come = |s: &mut State| match s.down.take(&mut buf[..piece]) {
            // What came before the end is still there.
            0 => (s.stage != Stage::Open || piece == 0).then_some(0),
            n => Some(n),
        };
        Ok(self.0.wait(Side::Ssh, come).await)
    }
}

impl<M: RawMutex> Write for Half<'_, M> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, ErrorKind> {
        let buf = &buf[..buf.len().min(PIECE)];
        let go = |s: &mut State| match s.up.put(buf) {
            _ if s.stage != Stage::Open => Some(Err(ErrorKind::ConnectionReset)),
            0 if !buf.is_empty() => None,
            n => Some(Ok(n)),
        };
        self.0.wait(Side::Ssh, go).await
    }

    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

impl<M: RawMutex> Dial for Far<'_, M> {
    type Reader<'a>
        = Half<'a, M>
    where
        Self: 'a;
    type Writer<'a>
        = Half<'a, M>
    where
        Self: 'a;

    async fn dial(&mut self, address: &str, port: u16) -> Option<(Half<'_, M>, Half<'_, M>)> {
        self.0.with(Side::Ssh, |s| {
            s.number = s.number.wrapping_add(1);
            (s.stage, s.address, s.port, s.found) = (Stage::Called, address.into(), port, None);
        });
        let answer = |s: &mut State| (s.stage != Stage::Called).then_some(s.stage == Stage::Open);
        self.0.wait(Side::Ssh, answer).await.then_some((Half(self.0), Half(self.0)))
    }

    async fn find(&mut self, name: &str) -> Option<[u8; 4]> {
        _ = self.dial(name, 0).await;
        self.0.with(Side::Ssh, |s| s.found.take())
    }

    fn close(&mut self) {
        self.0.with(Side::Ssh, |s| {
            s.number = s.number.wrapping_add(1);
            s.stage = Stage::Idle;
        });
    }
}

/// Opens the connections that SSH wants, one at a time, and carries them. It
/// never ends; run it in a task of its own, where the sockets are.
pub async fn carry<M: RawMutex, D: Dial>(wire: &Wire<M>, dial: &mut D) -> ! {
    loop {
        let called = |s: &mut State| (s.stage == Stage::Called).then_some((s.number, s.address, s.port));
        let (number, address, port) = wire.wait(Side::Net, called).await;
        let left = |s: &mut State| (s.number != number).then_some(());
        // Unless SSH has gone on meanwhile.
        let tell = |stage| {
            wire.with(Side::Net, |s| {
                if s.number == number {
                    s.stage = stage;
                }
            });
        };
        if port == 0 {
            if let Either::First(found) = select(dial.find(&address), wire.wait(Side::Net, left)).await {
                wire.with(Side::Net, |s| s.found = found.filter(|_| s.number == number));
            }
        } else if let Either::First(Some((mut from, mut to))) =
            select(dial.dial(&address, port), wire.wait(Side::Net, left)).await
        {
            wire.with(Side::Net, |s| {
                s.up.clear();
                s.down.clear();
            });
            tell(Stage::Open);
            let up = async {
                let mut buf = [0; PIECE];
                loop {
                    let go = |s: &mut State| match s.up.take(&mut buf) {
                        0 => (s.number != number).then_some(0),
                        n => Some(n),
                    };
                    let n = wire.wait(Side::Net, go).await;
                    if n == 0 || to.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
                _ = to.flush().await;
            };
            let down = async {
                let mut buf = [0; PIECE];
                loop {
                    let room = |s: &mut State| Some(s.down.room()).filter(|n| *n > 0);
                    let room = wire.wait(Side::Net, room).await.min(PIECE);
                    let Ok(n @ 1..) = from.read(&mut buf[..room]).await else { break };
                    wire.with(Side::Net, |s| s.down.put(&buf[..n]));
                }
            };
            // Whoever leaves says goodbye first, which `up` still carries.
            let end = async {
                wire.wait(Side::Net, left).await;
                Timer::after(GOODBYE).await;
            };
            select(select(up, down), end).await;
        }
        dial.close();
        tell(Stage::Over);
    }
}
