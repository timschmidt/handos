//! Whether there is a network, for everybody who wants to wait for one.
//!
//! `embassy-net` keeps one waker for whoever waits for an address. Two tasks
//! that wait there at the same time wake each other without end, and whoever
//! has less to say on that core never gets it. So one task asks the stack, and
//! all others ask [`Online`].

use core::cell::RefCell;
use core::future::poll_fn;
use core::task::Poll;
use embassy_net::Stack;
use embassy_sync::blocking_mutex::{Mutex, raw::RawMutex};
use embassy_sync::waitqueue::MultiWakerRegistration;

/// Tasks that can wait without disturbing each other now and then.
const WAITING: usize = 6;

/// See the [module's](self) description.
pub struct Online<M: RawMutex>(Mutex<M, RefCell<(bool, MultiWakerRegistration<WAITING>)>>);

impl<M: RawMutex> Default for Online<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: RawMutex> Online<M> {
    #[must_use]
    pub const fn new() -> Self {
        Self(Mutex::new(RefCell::new((false, MultiWakerRegistration::new()))))
    }

    /// There is a network, and it has given us an address.
    pub fn is_up(&self) -> bool {
        self.0.lock(|s| s.borrow().0)
    }

    /// Waits until there is one, or until there is none.
    pub fn until(&self, up: bool) -> impl Future<Output = ()> + '_ {
        poll_fn(move |cx| {
            self.0.lock(|s| {
                let (now, waiting) = &mut *s.borrow_mut();
                if *now == up {
                    return Poll::Ready(());
                }
                waiting.register(cx.waker());
                Poll::Pending
            })
        })
    }

    pub(crate) fn set(&self, up: bool) {
        self.0.lock(|s| {
            let (now, waiting) = &mut *s.borrow_mut();
            *now = up;
            waiting.wake();
        });
    }

    /// The one task that asks the stack, for ever. It hands each change on to
    /// `tell`, once everybody can know of it.
    pub async fn follow(&self, stack: Stack<'_>, mut tell: impl AsyncFnMut(bool)) -> ! {
        loop {
            stack.wait_config_up().await;
            self.set(true);
            tell(true).await;
            stack.wait_config_down().await;
            self.set(false);
            tell(false).await;
        }
    }
}
