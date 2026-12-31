//! Looks for keyboards, pairs, connects, and passes their keys on.
//!
//! [`serve`] is one task with everything in it. The controller runs only
//! between [`Order::On`] and [`Order::Off`]. One keyboard is connected at a time.
//!
//! The controller needs memory that others need too, see [`Rest`]: it stops for
//! them and starts again by itself.
//!
//! While nothing is connected and something is paired, it listens for a paired
//! one, and sends nothing until it hears it. Bluetooth lets no keyboard begin a
//! connection by itself: it says that it is there, and we come.

use crate::advert::Advert;
use crate::bond::{Address, Bond, MAX_BONDS};
use crate::gatt::{self, Plan};
use crate::guard::{Guard, Radio};
use crate::line::{Bonds, FOUND, Found, Line, News, Order, Stroke, Trouble};
use bt_hci::cmd::link_control::Disconnect;
use bt_hci::controller::ExternalController;
use bt_hci::param::{ConnHandle, DisconnectReason, FilterDuplicates};
use bt_hci_transport::{ReadHciError, Transport};
use core::cell::{Cell, RefCell};
use core::convert::Infallible;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_sync::blocking_mutex::raw::{NoopRawMutex, RawMutex};
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use hand_hid::Board;
use trouble_host::prelude::{
    AddrKind, BdAddr, BondInformation, Central, ConnectConfig, Connection, ConnectionEvent, HostResources,
    IdentityResolvingKey, IoCapabilities, LongTermKey, PairingFailedReason, RequestedConnParams, ScanConfig, Scanner,
    SecurityLevel,
};
use trouble_host::{Identity, Stack};

/// How long everything may take.
#[derive(Clone, Copy, Debug)]
pub struct Times {
    pub look: Duration,
    /// Until an address that was just heard answers. Some tell only every 1.3 s
    /// that they are there, and 5 s were too short for a PC that played one.
    pub connect: Duration,
    /// Before it is asked for encryption. Asked at once, a PC with BlueZ 5.88
    /// ended the connection, every time.
    pub settle: Duration,
    /// Until a paired one is encrypted.
    pub secure: Duration,
    /// All of the pairing, with the typing of the passkey. The other side may
    /// give up after 30 s without a message.
    pub pair: Duration,
    /// For the owner to say yes to one without a passkey.
    pub answer: Duration,
    /// To find the keys.
    pub find: Duration,
    /// Until a connection has ended that we end.
    pub end: Duration,
    /// After a paired one could not be used, twice as long each time, up to 16
    /// times this. If it was only gone, always a fifth of this.
    pub again: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            look: Duration::from_secs(60),
            connect: Duration::from_secs(12),
            settle: Duration::from_millis(300),
            secure: Duration::from_secs(5),
            pair: Duration::from_secs(90),
            answer: Duration::from_secs(60),
            find: Duration::from_secs(15),
            end: Duration::from_secs(2),
            again: Duration::from_secs(5),
        }
    }
}

/// Messages between the host stack and the controller: only those of a pairing
/// and of the connection's times, 65 bytes and a head at the most. They live
/// where they are, and need no pool.
pub struct Small([u8; Self::LEN]);

impl Small {
    const LEN: usize = 72;
}

impl AsRef<[u8]> for Small {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl AsMut<[u8]> for Small {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

impl trouble_host::Packet for Small {}

pub struct NoPool;

impl trouble_host::PacketPool for NoPool {
    type Packet = Small;
    const MTU: usize = Small::LEN;

    fn allocate() -> Option<Small> {
        Some(Small([0; Small::LEN]))
    }

    fn capacity() -> usize {
        // As many as wait at the same time, of one connection.
        4
    }
}

/// Listening to everybody around while the owner looks: half of the time, and
/// the names are asked for.
const LOOK: (Duration, Duration) = (Duration::from_millis(100), Duration::from_millis(50));
/// Listening for a paired one: an eighth of the time. A keyboard that wants to
/// come back tells so 10 to 50 times a second.
const WAIT: (Duration, Duration) = (Duration::from_millis(160), Duration::from_millis(20));

/// What a keyboard may ask for: the longest time until we hear of a key, and
/// until we notice that it is gone. So long a held key repeats.
const SLOWEST: Duration = Duration::from_millis(1000);
const NOTICE: Duration = Duration::from_millis(4000);

fn times() -> RequestedConnParams {
    RequestedConnParams {
        min_connection_interval: Duration::from_millis(15),
        max_connection_interval: Duration::from_millis(30),
        max_latency: 0,
        min_event_length: Duration::from_ticks(0),
        max_event_length: Duration::from_ticks(0),
        supervision_timeout: NOTICE,
    }
}

/// What of the wish we do, if anything.
fn agreed(wish: &RequestedConnParams) -> Option<RequestedConnParams> {
    let quiet = wish.max_connection_interval * (u32::from(wish.max_latency.min(499)) + 1);
    if !wish.is_valid() || quiet > SLOWEST {
        return None;
    }
    let supervision_timeout = wish.supervision_timeout.clamp(Duration::from_millis(2100), NOTICE);
    let out = RequestedConnParams { supervision_timeout, ..wish.clone() };
    out.is_valid().then_some(out)
}

fn theirs(a: Address) -> trouble_host::Address {
    trouble_host::Address::new(if a.random { AddrKind::RANDOM } else { AddrKind::PUBLIC }, BdAddr::new(a.bytes))
}

fn ours(a: &trouble_host::Address) -> Address {
    let mut bytes = [0; 6];
    bytes.copy_from_slice(a.addr.raw());
    Address { bytes, random: a.kind != AddrKind::PUBLIC }
}

/// Whether this is the one, now at that address.
fn is_at(bond: &Bond, at: Address) -> bool {
    bond.address == at
        || at.is_private()
            && bond
                .identity
                .and_then(IdentityResolvingKey::from_le_bytes)
                .is_some_and(|k| k.resolve_address(&BdAddr::new(at.bytes)))
}

/// Where the controller comes from.
pub trait Source {
    type Radio<'a>: Transport<Error: From<ReadHciError<Infallible>>>
    where
        Self: 'a;

    /// Starts it. Dropping it stops it.
    fn start(&mut self) -> Result<Self::Radio<'_>, NoRadio>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoRadio {
    /// It may be there later.
    Memory,
    Broken,
}

/// For whoever needs the memory of the controller for a while.
pub struct Rest<M: RawMutex> {
    wanted: AtomicUsize,
    changed: Signal<M, ()>,
    runs: AtomicBool,
}

impl<M: RawMutex> Default for Rest<M> {
    fn default() -> Self {
        Self::new()
    }
}

/// The controller stays off while there is one.
pub struct Resting<'a, M: RawMutex>(&'a Rest<M>);

impl<M: RawMutex> Drop for Resting<'_, M> {
    fn drop(&mut self) {
        self.0.wanted.fetch_sub(1, Ordering::AcqRel);
        self.0.changed.signal(());
    }
}

impl<M: RawMutex> Rest<M> {
    #[must_use]
    pub const fn new() -> Self {
        Self { wanted: AtomicUsize::new(0), changed: Signal::new(), runs: AtomicBool::new(false) }
    }

    /// Whether the controller runs, for whatever.
    pub fn is_running(&self) -> bool {
        self.runs.load(Ordering::Acquire)
    }

    /// Stops the controller and waits until it is off. All keys are up then.
    pub async fn ask(&self) -> Resting<'_, M> {
        self.wanted.fetch_add(1, Ordering::AcqRel);
        let out = Resting(self);
        self.changed.signal(());
        while self.is_running() {
            Timer::after_millis(10).await;
        }
        out
    }

    fn is_wanted(&self) -> bool {
        self.wanted.load(Ordering::Acquire) > 0
    }

    async fn wanted(&self) {
        while !self.is_wanted() {
            self.changed.wait().await;
        }
    }
}

/// So often a connection is begun that does not come about.
const TRIES: u8 = 4;

/// How [`run`] ended.
enum End {
    Off,
    /// Somebody needs its memory. These are paired by now.
    Rest(Bonds),
    Failed(Bonds),
}

/// Until there may be memory again.
const MEMORY: Duration = Duration::from_secs(2);
/// After a failure.
const FAILED: Duration = Duration::from_millis(500);
/// So often in a row it may fail within a minute.
const FAILURES: u8 = 3;

/// The whole of Bluetooth, for ever.
pub async fn serve<S: Source, M: RawMutex>(source: &mut S, line: &Line<M>, rest: &Rest<M>, times: &Times) -> ! {
    loop {
        match line.orders.receive().await {
            Order::On { own, bonds } => {
                let well = on(source, line, rest, times, own, bonds).await;
                line.news.send(News::Off(well)).await;
            }
            // The answer that somebody may wait for.
            Order::Off => line.news.send(News::Off(true)).await,
            _ => {}
        }
    }
}

/// Until it is switched off (true) or has failed too often.
async fn on<S: Source, M: RawMutex>(
    source: &mut S,
    line: &Line<M>,
    rest: &Rest<M>,
    times: &Times,
    own: Address,
    mut bonds: Bonds,
) -> bool {
    let (mut failures, mut rests) = (0, false);
    loop {
        let start = Instant::now();
        let pause = if rest.is_wanted() {
            None
        } else {
            rest.runs.store(true, Ordering::Release);
            // Dropped before `runs` says so.
            let end = match source.start() {
                Ok(radio) => {
                    rests = false;
                    Some(run(radio, line, rest, own, bonds, times).await)
                }
                Err(NoRadio::Memory) => None,
                Err(NoRadio::Broken) => Some(End::Failed(bonds)),
            };
            rest.runs.store(false, Ordering::Release);
            match end {
                Some(End::Off) => return true,
                Some(End::Rest(b)) => {
                    bonds = b;
                    None
                }
                Some(End::Failed(b)) => {
                    bonds = b;
                    failures = if start.elapsed() > Duration::from_secs(60) { 1 } else { failures + 1 };
                    if failures == FAILURES {
                        return false;
                    }
                    Some(FAILED)
                }
                None => Some(MEMORY),
            }
        };
        if !rests && pause != Some(FAILED) {
            rests = true;
            line.news.send(News::Rests).await;
        }
        let end = pause.map_or(Instant::MAX, |p| Instant::now() + p);
        // The order may be one that lasts, and then it is waited for again.
        loop {
            match select3(line.orders.receive(), rest.changed.wait(), Timer::at(end)).await {
                Either3::First(Order::Off) => return true,
                Either3::First(Order::Bonds(b)) => bonds = b,
                Either3::First(Order::Look) => line.news.send(News::Looked).await,
                Either3::First(Order::Pair(_)) => line.news.send(News::Failed(Trouble::Gone)).await,
                Either3::First(_) => {}
                Either3::Second(()) | Either3::Third(()) => break,
            }
        }
    }
}

/// What to do next.
enum Goal {
    Off,
    Rest,
    /// End a connection that came too late.
    End,
    Pair(Found),
    /// This one is there, at this address.
    Return(Bond, Address),
}

struct Desk<'a, M: RawMutex> {
    line: &'a Line<M>,
    times: &'a Times,
    bonds: RefCell<Bonds>,
    /// An order that ended what was going on, and is still to be done.
    next: RefCell<Option<Order>>,
    answer: Signal<NoopRawMutex, bool>,
    /// Whom a bond with this address belongs to is in use.
    with: Cell<Option<Address>>,
    /// The keyboard that is connected may type, and the interface knows.
    ready: Cell<bool>,
    /// Keys were passed on since the last [`Stroke::Release`].
    typed: Cell<bool>,
    /// The last one that was ready, and how: it may type at once when it comes
    /// back, while its places are looked up again.
    known: RefCell<Option<(Bond, Plan)>>,
    rest: &'a Rest<M>,
}

/// Runs until the owner switches it off, somebody needs its memory, or the
/// controller or the host stack fail. Then nothing is held any more.
async fn run<T: Transport, M: RawMutex>(
    radio: T,
    line: &Line<M>,
    rest: &Rest<M>,
    own: Address,
    bonds: Bonds,
    times: &Times,
) -> End
where
    T::Error: From<ReadHciError<Infallible>>,
{
    let guard = Guard::new(radio);
    let desk = Desk {
        line,
        times,
        bonds: RefCell::new(bonds),
        next: RefCell::new(None),
        answer: Signal::new(),
        with: Cell::new(None),
        ready: Cell::new(false),
        typed: Cell::new(false),
        known: RefCell::new(None),
        rest,
    };
    let done = {
        let controller: ExternalController<_, 2> = ExternalController::new(Radio(&guard));
        let mut room: HostResources<NoPool, 1, 1, 1, 1> = HostResources::new();
        let stack = trouble_host::new(controller, &mut room)
            .set_random_address(theirs(own))
            .set_io_capabilities(IoCapabilities::DisplayOnly)
            .build();
        let mut runner = stack.runner();
        let mut central = stack.central();
        select3(runner.run(), guard.serve(), desk.work(&stack, &mut central, &guard)).await
    };
    desk.release().await;
    match done {
        Either3::Third(true) => End::Off,
        Either3::Third(false) => End::Rest(desk.bonds.into_inner()),
        _ => {
            // Of whom that was, nobody knows any more.
            line.news.send(News::Lost).await;
            End::Failed(desk.bonds.into_inner())
        }
    }
}

type Host<'a, T> = ExternalController<Radio<'a, T>, 2>;

impl<M: RawMutex> Desk<'_, M> {
    /// Every key is up now, whatever the keyboard said last.
    async fn release(&self) {
        if self.typed.take() {
            self.line.keys.send(Stroke::Release).await;
        }
    }

    async fn tell(&self, news: News) {
        self.line.news.send(news).await;
    }

    /// Until it is switched off (true) or somebody needs the memory.
    async fn work<'s, T: Transport>(
        &self,
        stack: &'s Stack<'_, Host<'_, T>, NoPool>,
        central: &mut Central<'s, Host<'_, T>, NoPool>,
        guard: &Guard<T>,
    ) -> bool
    where
        T::Error: From<ReadHciError<Infallible>>,
    {
        self.tell(News::On).await;
        // How often in a row a paired one could not be used, and until when
        // none is tried.
        let (mut vain, mut rest) = (0, Instant::MIN);
        loop {
            let goal = self.idle(central, guard, rest).await;
            if matches!(goal, Goal::Off | Goal::Rest | Goal::End) {
                self.leave(stack, guard).await;
            }
            let (at, bond) = match &goal {
                Goal::Off => return true,
                Goal::Rest => return false,
                Goal::End => continue,
                Goal::Pair(f) => (f.address, None),
                Goal::Return(b, at) => (*at, Some(*b)),
            };
            // The host stack gets to know one bond, at the address of today: so
            // it has no reason to resolve any, and cannot take another.
            while let Some(id) = stack.with_bond_information(|b| b.first().map(|b| b.identity)) {
                _ = stack.remove_bond_information(id);
            }
            if let Some(b) = &bond {
                let level = if b.checked { SecurityLevel::EncryptedAuthenticated } else { SecurityLevel::Encrypted };
                let id = Identity { addr: theirs(at), irk: None };
                let key = LongTermKey::from_le_bytes(b.key);
                _ = stack.add_bond_information(BondInformation::new(id, key, level, true));
            }
            self.with.set(bond.map(|b| b.address));
            self.answer.reset();
            self.ready.set(false);
            let mut tries = 1;
            let ended = loop {
                let ended = select(self.meet(stack, central, guard, at, &goal), self.cut()).await;
                let again = matches!(ended, Either::First(Trouble::Gone)) && guard.never_was() && tries < TRIES;
                if !again {
                    break ended;
                }
                tries += 1;
                self.leave(stack, guard).await;
            };
            // Whatever happened: no more keys, and no connection.
            guard.open(Default::default());
            guard.allow_pairing(false);
            self.with.set(None);
            self.leave(stack, guard).await;
            match (ended, bond) {
                _ if self.ready.get() => {
                    self.release().await;
                    self.tell(News::Lost).await;
                    (vain, rest) = (0, Instant::MIN);
                }
                (Either::First(why), None) => self.tell(News::Failed(why)).await,
                (Either::First(why), Some(b)) => {
                    // Out of reach is nothing to talk about.
                    if why != Trouble::Gone {
                        self.tell(News::Unusable(b.address, why)).await;
                    }
                    // It was heard just now, so it may be here in a moment, and
                    // then somebody waits for it.
                    if why == Trouble::Gone {
                        (vain, rest) = (0, Instant::now() + self.times.again / 5);
                    } else {
                        rest = Instant::now() + self.times.again * (1 << vain);
                        vain = (vain + 1).min(4);
                    }
                }
                (Either::Second(()), _) => {}
            }
        }
    }

    /// Ends the connection, if there is one.
    async fn leave<T: Transport>(&self, stack: &Stack<'_, Host<'_, T>, NoPool>, guard: &Guard<T>)
    where
        T::Error: From<ReadHciError<Infallible>>,
    {
        let work = async {
            while let Some(link) = guard.link() {
                let mut any = false;
                for c in stack.connections() {
                    c.disconnect();
                    any = true;
                }
                // It came when nobody waited for it any more: the host stack has
                // it, but gives it to nobody, and has no room for another.
                if !any {
                    let why = DisconnectReason::RemoteUserTerminatedConn;
                    _ = stack.command(Disconnect::new(ConnHandle::new(link), why)).await;
                }
                _ = with_timeout(self.times.end / 4, guard.ended()).await;
            }
        };
        _ = with_timeout(self.times.end, work).await;
    }

    /// Orders that come while something goes on. Ends with one that ends it.
    async fn cut(&self) {
        loop {
            let order = match select(self.line.orders.receive(), self.rest.wanted()).await {
                Either::First(o) => o,
                Either::Second(()) => return,
            };
            match order {
                Order::On { .. } | Order::Calm => {}
                Order::Cancel => return,
                Order::Answer(yes) => self.answer.signal(yes),
                Order::Bonds(b) => {
                    self.bonds.replace(b);
                    let with = self.with.get();
                    if with.is_some() && !b.iter().flatten().any(|b| Some(b.address) == with) {
                        return;
                    }
                }
                o @ (Order::Off | Order::Look | Order::Pair(_)) => {
                    self.next.replace(Some(o));
                    return;
                }
            }
        }
    }

    /// Nothing is connected: looks for keyboards if the owner wants to, waits
    /// for paired ones from `rest` on, or does nothing at all.
    async fn idle<'s, T: Transport>(
        &self,
        central: &mut Central<'s, Host<'_, T>, NoPool>,
        guard: &Guard<T>,
        rest: Instant,
    ) -> Goal
    where
        T::Error: From<ReadHciError<Infallible>>,
    {
        let mut until: Option<Instant> = None;
        let mut found = [None; FOUND];
        loop {
            if self.rest.is_wanted() {
                if until.is_some() {
                    self.tell(News::Looked).await;
                }
                return Goal::Rest;
            }
            // What was heard for the last purpose.
            while select(guard.advert(), core::future::ready(())).await.is_first() {}
            let bonds = *self.bonds.borrow();
            let waits = bonds.iter().any(Option::is_some);
            // If none of them changes its address, the controller itself drops
            // what comes from others.
            let known: heapless::Vec<_, MAX_BONDS> = bonds.iter().flatten().map(|b| theirs(b.address)).collect();
            let alone = until.is_none() && bonds.iter().flatten().all(|b| b.identity.is_none());
            let now = Instant::now();
            let listens = until.is_some() || waits && now >= rest;
            let session = if listens {
                let (interval, window) = if until.is_some() { LOOK } else { WAIT };
                let how = ScanConfig {
                    active: until.is_some(),
                    filter_accept_list: if alone { &known } else { &[] },
                    interval,
                    window,
                    // As long as the controller remembers them.
                    filter_duplicates: FilterDuplicates::Enabled,
                    ..ScanConfig::default()
                };
                // If it does not work, the next order may.
                Scanner::new(central).scan(&how).await.ok()
            } else {
                None
            };
            let end = match until {
                Some(t) => t,
                None if waits && !listens => rest,
                None => Instant::MAX,
            };
            // Until something is different.
            let goal = loop {
                let order = self.next.borrow_mut().take();
                let came = match order {
                    Some(o) => Either3::First(o),
                    None => {
                        let orders = select3(self.line.orders.receive(), self.rest.wanted(), guard.linked());
                        match select3(orders, guard.advert(), Timer::at(end)).await {
                            Either3::First(Either3::First(o)) => Either3::First(o),
                            Either3::First(Either3::Second(())) => break None,
                            Either3::First(Either3::Third(())) => break Some(Goal::End),
                            Either3::Second(a) => Either3::Second(a),
                            Either3::Third(()) => Either3::Third(()),
                        }
                    }
                };
                match came {
                    Either3::First(Order::Off) => break Some(Goal::Off),
                    Either3::First(Order::Pair(f)) => break Some(Goal::Pair(f)),
                    Either3::First(Order::Look) => {
                        (until, found) = (Some(Instant::now() + self.times.look), [None; FOUND]);
                        break None;
                    }
                    Either3::First(Order::Calm) if until.is_some() => {
                        until = None;
                        break None;
                    }
                    Either3::First(Order::Bonds(b)) => {
                        self.bonds.replace(b);
                        break None;
                    }
                    Either3::First(_) => {}
                    Either3::Second(a) if until.is_some() => {
                        if note(&mut found, &a) {
                            // The interface may be busy; the next advert tells it all.
                            _ = self.line.news.try_send(News::Seen(found));
                        }
                    }
                    Either3::Second(a) => {
                        let who = self.bonds.borrow().iter().flatten().find(|b| a.open && is_at(b, a.address)).copied();
                        if let Some(b) = who {
                            break Some(Goal::Return(b, a.address));
                        }
                    }
                    Either3::Third(()) => {
                        if until.take().is_some() {
                            self.tell(News::Seen(found)).await;
                            self.tell(News::Looked).await;
                        }
                        break None;
                    }
                }
            };
            if let Some(s) = session {
                s.stop().await;
            }
            if let Some(g) = goal {
                return g;
            }
        }
    }

    /// From the connection to its end, and why. What it says counts only if the
    /// keyboard was not [`ready`](Self::ready).
    async fn meet<'s, T: Transport>(
        &self,
        stack: &'s Stack<'_, Host<'_, T>, NoPool>,
        central: &mut Central<'s, Host<'_, T>, NoPool>,
        guard: &Guard<T>,
        at: Address,
        goal: &Goal,
    ) -> Trouble
    where
        T::Error: From<ReadHciError<Infallible>>,
    {
        let peer = [theirs(at)];
        let how = ConnectConfig {
            scan_config: ScanConfig {
                filter_accept_list: &peer,
                interval: Duration::from_millis(60),
                window: Duration::from_millis(30),
                ..ScanConfig::default()
            },
            connect_params: times(),
        };
        let conn = match with_timeout(self.times.connect, central.connect(&how)).await {
            Ok(Ok(c)) => c,
            _ => return Trouble::Gone,
        };
        let bond = match goal {
            Goal::Return(b, _) => {
                let work = self.secure(stack, &conn, guard);
                match with_timeout(self.times.secure, work).await {
                    Ok(Ok(())) => *b,
                    Ok(Err(why)) => return why,
                    Err(_) => return Trouble::Gone,
                }
            }
            Goal::Pair(f) => {
                let work = self.pair(stack, &conn, guard, f);
                match with_timeout(self.times.pair, work).await {
                    Ok(Ok(b)) => b,
                    Ok(Err(why)) => return why,
                    Err(_) => return Trouble::Passkey,
                }
            }
            Goal::Off | Goal::Rest | Goal::End => return Trouble::Gone,
        };
        // If it is forgotten from now on, it goes.
        self.with.set(Some(bond.address));
        // From here on nothing about the encryption may change any more.
        let calm = async {
            loop {
                if ends(stack, &conn, conn.next().await).await {
                    return;
                }
            }
        };
        match select(calm, self.keys(guard, bond, matches!(goal, Goal::Pair(_)))).await {
            Either::First(()) => Trouble::Gone,
            Either::Second(why) => why,
        }
    }

    /// Encrypts with the key that is kept. No message of a pairing goes
    /// through, so there is no other way to it.
    async fn secure<T: Transport>(
        &self,
        stack: &Stack<'_, Host<'_, T>, NoPool>,
        conn: &Connection<'_, NoPool>,
        guard: &Guard<T>,
    ) -> Result<(), Trouble>
    where
        T::Error: From<ReadHciError<Infallible>>,
    {
        Timer::after(self.times.settle).await;
        conn.request_security().map_err(|_| Trouble::Refused)?;
        loop {
            // If it refuses, the host stack would pair again, which goes nowhere.
            let event = match select(guard.unknown(), conn.next()).await {
                Either::First(()) => return Err(Trouble::Forgotten),
                Either::Second(e) => e,
            };
            match event {
                ConnectionEvent::Encrypted { .. } if guard.is_encrypted() => return Ok(()),
                ConnectionEvent::PairingComplete { .. } => {}
                // The host stack says so too if the connection ended meanwhile,
                // and then nothing is wrong with the key.
                ConnectionEvent::BondLost | ConnectionEvent::PairingFailed(_) => {
                    return Err(if guard.is_unknown() { Trouble::Forgotten } else { Trouble::Gone });
                }
                e => {
                    if ends(stack, conn, e).await {
                        return Err(Trouble::Gone);
                    }
                }
            }
        }
    }

    async fn pair<T: Transport>(
        &self,
        stack: &Stack<'_, Host<'_, T>, NoPool>,
        conn: &Connection<'_, NoPool>,
        guard: &Guard<T>,
        found: &Found,
    ) -> Result<Bond, Trouble>
    where
        T::Error: From<ReadHciError<Infallible>>,
    {
        guard.allow_pairing(true);
        conn.set_bondable(true).map_err(|_| Trouble::Gone)?;
        conn.request_security().map_err(|_| Trouble::Refused)?;
        let mut shown = false;
        let (level, bond) = loop {
            match conn.next().await {
                ConnectionEvent::PassKeyDisplay(key) => {
                    shown = true;
                    self.tell(News::Passkey(key.value())).await;
                }
                ConnectionEvent::PairingComplete { security_level, bond } => {
                    // It will not remember us, so there is nothing to keep.
                    break (security_level, bond.ok_or(Trouble::Refused)?);
                }
                ConnectionEvent::PairingFailed(why) => {
                    use trouble_host::Error::{Security, Timeout};
                    return Err(match why {
                        Security(PairingFailedReason::AuthenticationRequirements)
                        | Security(PairingFailedReason::EncryptionKeySize)
                            if !shown =>
                        {
                            Trouble::TooOld
                        }
                        Security(
                            PairingFailedReason::ConfirmValueFailed
                            | PairingFailedReason::PasskeyEntryFailed
                            | PairingFailedReason::DHKeyCheckFailed,
                        )
                        | Timeout
                            if shown =>
                        {
                            Trouble::Passkey
                        }
                        _ => Trouble::Refused,
                    });
                }
                // Those that we did not offer.
                ConnectionEvent::PassKeyConfirm(_) | ConnectionEvent::PassKeyInput | ConnectionEvent::OobRequest => {
                    return Err(Trouble::Refused);
                }
                e => {
                    if ends(stack, conn, e).await {
                        return Err(if shown { Trouble::Passkey } else { Trouble::Gone });
                    }
                }
            }
        };
        guard.allow_pairing(false);
        if !guard.is_encrypted() || level == SecurityLevel::NoEncryption {
            return Err(Trouble::Refused);
        }
        // What the host stack calls authenticated had a passkey.
        let checked = level == SecurityLevel::EncryptedAuthenticated && shown;
        let private = found.address.is_private();
        let bond = Bond {
            name: found.name,
            address: if private { ours(&bond.identity.addr) } else { found.address },
            identity: bond.identity.irk.filter(|_| private).map(IdentityResolvingKey::to_le_bytes),
            key: bond.ltk.to_le_bytes(),
            checked,
        };
        // Its address will be another one, and nobody could tell whose.
        if private && bond.identity.is_none() {
            return Err(Trouble::Refused);
        }
        if !checked {
            self.tell(News::Unchecked).await;
            let gone = async {
                loop {
                    if ends(stack, conn, conn.next().await).await {
                        return;
                    }
                }
            };
            match with_timeout(self.times.answer, select(self.answer.wait(), gone)).await {
                Ok(Either::First(true)) => {}
                Ok(Either::Second(())) => return Err(Trouble::Gone),
                _ => return Err(Trouble::Refused),
            }
        }
        Ok(bond)
    }

    /// Finds the places that send keys, and passes on what comes from there. Only
    /// for one that is encrypted with the key of `bond`.
    async fn keys<T: Transport>(&self, guard: &Guard<T>, bond: Bond, new: bool) -> Trouble {
        let mut board = Board::default();
        // It wakes up for a key, and may send it before we have asked anything.
        let known = self.known.borrow().filter(|(b, _)| !new && *b == bond).map(|k| k.1);
        if let Some(plan) = &known {
            guard.open(plan.inputs.map(|i| i.0));
            self.ready.set(true);
            self.tell(News::Back(bond.address)).await;
        }
        let find = with_timeout(self.times.find, gatt::find(guard));
        let found = match &known {
            Some(plan) => match select(find, self.pass(guard, plan, &mut board)).await {
                Either::First(f) => f,
                Either::Second(never) => match never {},
            },
            None => find.await,
        };
        let plan = match found {
            Ok(Ok(p)) => p,
            Ok(Err(gatt::Error::NoKeyboard)) => return Trouble::NoKeyboard,
            Ok(Err(gatt::Error::Lost)) => return Trouble::Gone,
            _ => return Trouble::Refused,
        };
        self.known.replace(Some((bond, plan)));
        guard.open(plan.inputs.map(|i| i.0));
        if new {
            self.ready.set(true);
            self.tell(News::Paired(bond)).await;
        } else if known.is_none() {
            self.ready.set(true);
            self.tell(News::Back(bond.address)).await;
        }
        match self.pass(guard, &plan, &mut board).await {}
    }

    async fn pass<T: Transport>(&self, guard: &Guard<T>, plan: &Plan, board: &mut Board) -> Infallible {
        loop {
            let r = guard.report().await;
            if let Some((_, id)) = plan.inputs.iter().find(|i| i.0 == r.handle) {
                board.report(&plan.map, *id, r.data());
            }
            while let Some(c) = board.take() {
                self.typed.set(true);
                self.line.keys.send(Stroke::Key(c)).await;
            }
        }
    }
}

/// Whether this event is the end of the connection for us. Answers wishes for
/// other times.
async fn ends<T: Transport>(
    stack: &Stack<'_, Host<'_, T>, NoPool>,
    conn: &Connection<'_, NoPool>,
    event: ConnectionEvent,
) -> bool
where
    T::Error: From<ReadHciError<Infallible>>,
{
    match event {
        ConnectionEvent::RequestConnectionParams(wish) => {
            _ = match agreed(wish.params()) {
                Some(p) => wish.accept(Some(&p), stack).await,
                None => wish.reject(stack).await,
            };
            !conn.is_connected()
        }
        ConnectionEvent::Disconnected { .. }
        | ConnectionEvent::PassKeyDisplay(_)
        | ConnectionEvent::PassKeyConfirm(_)
        | ConnectionEvent::PassKeyInput
        | ConnectionEvent::PairingFailed(_)
        | ConnectionEvent::BondLost
        | ConnectionEvent::OobRequest => true,
        ConnectionEvent::Encrypted { .. } | ConnectionEvent::PairingComplete { .. } => false,
        _ => false,
    }
}

/// Adds what was heard to the list. True if it looks different now.
fn note(list: &mut [Option<Found>; FOUND], a: &Advert) -> bool {
    if let Some(f) = list.iter_mut().flatten().find(|f| f.address == a.address) {
        f.signal = a.signal;
        // The name often comes only with the answer to our question.
        let news = !a.name.is_empty() && f.name != a.name;
        if news {
            f.name = a.name;
        }
        return news;
    }
    if !a.keyboard || !a.open {
        return false;
    }
    let new = Found { address: a.address, name: a.name, signal: a.signal };
    if let Some(free) = list.iter_mut().find(|f| f.is_none()) {
        *free = Some(new);
        return true;
    }
    // Rather the near ones.
    match list.iter_mut().flatten().min_by_key(|f| f.signal) {
        Some(weakest) if weakest.signal < a.signal => {
            *weakest = new;
            true
        }
        _ => false,
    }
}
