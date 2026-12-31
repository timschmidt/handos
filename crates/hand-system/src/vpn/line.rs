//! Between the screens, which know what the owner wants, and the task with the
//! sockets, `crate::tunnel::run`. What may leave the device is decided in
//! here too: the [`Rule`] changes in the same moment as the wish, and not when
//! the other thread gets to it.

use core::cell::RefCell;
use core::future::poll_fn;
use core::task::Poll;
use embassy_sync::blocking_mutex::{Mutex, raw::RawMutex};
use embassy_sync::waitqueue::{MultiWakerRegistration, WakerRegistration};
use hand_wg::conf::{NETS, NOTHING};
use hand_wg::tunnel::Stamps;
use hand_wg::{Conf, Ip, Net, guard::Rule};

/// What the owner wants.
#[expect(clippy::large_enum_variant, reason = "there is one, and nothing allocates here")]
#[derive(Debug)]
pub enum Wish {
    Off,
    /// A tunnel that cannot be read, or not before somebody has unlocked the
    /// device: nothing goes around it.
    Shut,
    /// `all`: nothing leaves beside it.
    On {
        conf: Conf,
        all: bool,
        stamps: Stamps,
    },
}

/// The tunnel's own, the terminal's and that of the messages.
const TASKS: usize = 3;

/// How the tunnel is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Way {
    #[default]
    Off,
    /// There is no Wi-Fi.
    Offline,
    /// The other side's name was not found.
    NoName,
    /// It is being agreed on.
    Trying,
    /// It works; or it did, and nobody has needed it since.
    Up,
    /// The other side does not answer. It is tried again.
    Silent,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Told {
    pub way: Way,
    /// When keys were last agreed on, ms since the start.
    pub agreed: Option<u64>,
    /// Bytes that came and went.
    pub bytes: (u64, u64),
    /// Frames that were held back since the start.
    pub held: u32,
    /// All the times that it was given for handshakes are used up: it wants a
    /// new wish.
    pub spent: bool,
}

/// Which stack leads to an address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    /// The Wi-Fi's.
    Near,
    /// The tunnel's.
    Far,
}

struct State {
    /// Counts the wishes.
    number: u32,
    wish: Option<Wish>,
    rule: Rule,
    /// What lies behind the tunnel, and whether somebody there is asked for names.
    nets: [Net; NETS],
    names: bool,
    told: Told,
    news: bool,
    /// Of the screens, and of the tasks with the sockets.
    shown: WakerRegistration,
    tasks: MultiWakerRegistration<TASKS>,
}

/// See the [module's](self) description. 1 KB, for PSRAM: a key passes through.
pub struct Line<M: RawMutex>(Mutex<M, RefCell<State>>);

impl<M: RawMutex> Default for Line<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: RawMutex> Line<M> {
    /// Shut, until somebody has looked what the owner wants.
    #[must_use]
    pub const fn new() -> Self {
        let told = Told { way: Way::Off, agreed: None, bytes: (0, 0), held: 0, spent: false };
        Self(Mutex::new(RefCell::new(State {
            number: 0,
            wish: None,
            rule: Rule::SHUT,
            nets: [NOTHING; NETS],
            names: false,
            told,
            news: false,
            shown: WakerRegistration::new(),
            tasks: MultiWakerRegistration::new(),
        })))
    }

    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        self.0.lock(|s| f(&mut s.borrow_mut()))
    }

    /// From now on this counts. What was open by another way ends.
    pub fn wish(&self, wish: Wish) {
        self.with(|s| {
            s.number = s.number.wrapping_add(1);
            (s.rule, s.names, s.nets) = match &wish {
                Wish::Off => (Rule::FREE, false, [NOTHING; NETS]),
                Wish::Shut => (Rule::SHUT, false, [NOTHING; NETS]),
                Wish::On { conf, all, .. } => (Rule::new(conf, *all), asked(conf).next().is_some(), conf.allowed),
            };
            s.wish = Some(wish);
            (s.told.way, s.told.spent) = (Way::Off, false);
            s.tasks.wake();
        });
    }

    #[must_use]
    pub fn told(&self) -> Told {
        self.with(|s| s.told)
    }

    /// The owner wants that nothing goes around the tunnel, and it does not work:
    /// whoever wants the network now gets none.
    #[must_use]
    pub fn is_shut(&self) -> bool {
        self.with(|s| s.rule.is_shut() && s.told.way != Way::Up)
    }

    /// Waits until the tunnel is in another way. For one task.
    pub fn news(&self) -> impl Future<Output = ()> + '_ {
        poll_fn(|cx| {
            self.with(|s| {
                if core::mem::take(&mut s.news) {
                    return Poll::Ready(());
                }
                s.shown.register(cx.waker());
                Poll::Pending
            })
        })
    }

    /// Which way leads there; `None` if there is none.
    #[must_use]
    pub fn side(&self, to: Ip) -> Option<Side> {
        self.with(|s| {
            let inside = s.nets.iter().any(|n| *n != NOTHING && n.has(to));
            if inside { Some(Side::Far) } else { (!s.rule.is_shut()).then_some(Side::Near) }
        })
    }

    /// Whom to ask for a name.
    #[must_use]
    pub fn names(&self) -> Option<Side> {
        self.with(|s| if s.names { Some(Side::Far) } else { (!s.rule.is_shut()).then_some(Side::Near) })
    }
}

/// The half of the task.
#[cfg(feature = "stack")]
impl<M: RawMutex> Line<M> {
    /// The number of the present wish.
    pub(crate) fn number(&self) -> u32 {
        self.with(|s| s.number)
    }

    pub(crate) fn take(&self) -> (u32, Option<Wish>) {
        self.with(|s| (s.number, s.wish.take()))
    }

    /// Waits until there is another wish than this one.
    pub(crate) fn changed(&self, number: u32) -> impl Future<Output = ()> + '_ {
        poll_fn(move |cx| {
            self.with(|s| {
                if s.number != number {
                    return Poll::Ready(());
                }
                s.tasks.register(cx.waker());
                Poll::Pending
            })
        })
    }

    /// Unless there is another wish meanwhile.
    pub(crate) fn tell(&self, number: u32, f: impl FnOnce(&mut Told)) {
        self.with(|s| {
            if s.number == number {
                let before = (s.told.way, s.told.spent);
                f(&mut s.told);
                if (s.told.way, s.told.spent) != before {
                    s.news = true;
                    s.shown.wake();
                }
            }
        });
    }

    /// Something else is new that the screens should look at.
    pub(crate) fn nudge(&self) {
        self.with(|s| {
            s.news = true;
            s.shown.wake();
        });
    }

    /// Where its datagrams go, and from which port.
    pub(crate) fn set_tunnel(&self, number: u32, to: Option<(hand_wg::Endpoint, u16)>) {
        self.with(|s| {
            if s.number == number {
                s.rule.set_tunnel(to);
            }
        });
    }

    /// Everything may leave.
    pub(crate) fn is_free(&self) -> bool {
        self.with(|s| s.rule.is_free())
    }

    /// Whether this frame may leave by the Wi-Fi.
    pub(crate) fn lets(&self, frame: &[u8]) -> bool {
        self.with(|s| {
            let lets = s.rule.lets(frame);
            s.told.held = s.told.held.wrapping_add(u32::from(!lets));
            lets
        })
    }
}

/// The servers for names that the tunnel leads to. Others cannot be asked, and
/// then those of the Wi-Fi are, if they may.
pub(crate) fn asked(conf: &Conf) -> impl Iterator<Item = Ip> + '_ {
    conf.dns.iter().copied().filter(|d| *d != [0; 4] && conf.leads_to(*d))
}
