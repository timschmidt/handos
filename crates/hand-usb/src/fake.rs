//! A USB controller that is none, and the computer at its other end, for tests
//! and the simulator. Both run in one thread, and nothing touches the USB of
//! the PC.
//!
//! The controller does what `embassy-usb-driver` demands: an endpoint holds two
//! packets, a reset closes all but the first, and closing one ends what waits on
//! it. A computer that waits in vain gives up, as a real one does.

use crate::PACKET;
use embassy_usb_driver::{
    Bus, Direction, Driver, Endpoint, EndpointAddress, EndpointAllocError, EndpointConfig, EndpointDisabledError,
    EndpointError, EndpointIn, EndpointInfo, EndpointOut, Event, Speed, Unsupported,
};
use hand_fs::{BlockDevice, SECTOR_SIZE, Sector};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::poll_fn;
use std::rc::Rc;
use std::task::Poll;
use std::vec::Vec;

/// Packets that an endpoint holds.
const HELD: usize = 2;

#[derive(Default)]
struct Way {
    is_open: bool,
    is_stalled: bool,
    packets: VecDeque<Vec<u8>>,
}

/// The answer to a control request.
enum Reply {
    Data(Vec<u8>),
    Stall,
}

#[derive(Default)]
struct Wire {
    /// The device shows itself.
    is_on: bool,
    events: VecDeque<Event>,
    reply: Option<Reply>,
    address: u8,
    /// To the computer, and from it.
    ways: [Way; 2],
    allocated: [bool; 2],
}

type Shared = Rc<RefCell<Wire>>;

fn of(d: Direction) -> usize {
    match d {
        Direction::In => 0,
        Direction::Out => 1,
    }
}

/// Asks again and again until there is an answer.
async fn until<T>(mut f: impl FnMut() -> Option<T>) -> T {
    poll_fn(|cx| match f() {
        Some(t) => Poll::Ready(t),
        None => {
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await
}

/// Lets the others do something, so many times.
pub async fn rest(mut times: u32) {
    until(|| {
        let done = times == 0;
        times = times.saturating_sub(1);
        done.then_some(())
    })
    .await;
}

/// A cable: the controller for [`lend`](crate::lend), and the computer.
#[must_use]
pub fn cable() -> (Controller, Computer) {
    let wire = Shared::default();
    (Controller(wire.clone()), Computer { wire, tag: 0, patience: 50_000 })
}

pub struct Controller(Shared);
pub struct Line(Shared);
pub struct End(Shared, EndpointInfo);

impl Controller {
    fn alloc(&mut self, c: &EndpointConfig, d: Direction) -> Result<End, EndpointAllocError> {
        if core::mem::replace(&mut self.0.borrow_mut().allocated[of(d)], true) {
            return Err(EndpointAllocError);
        }
        let addr = EndpointAddress::from_parts(1, d);
        Ok(End(self.0.clone(), EndpointInfo::new(addr, c.ep_type, c.max_packet_size, c.interval)))
    }
}

impl Driver<'static> for Controller {
    type EndpointOut = End;
    type EndpointIn = End;
    type Bus = Line;

    fn max_speed(&self) -> Speed {
        Speed::Full
    }
    fn alloc_endpoint_out(&mut self, c: &EndpointConfig) -> Result<End, EndpointAllocError> {
        self.alloc(c, Direction::Out)
    }
    fn alloc_endpoint_in(&mut self, c: &EndpointConfig) -> Result<End, EndpointAllocError> {
        self.alloc(c, Direction::In)
    }
    fn start(self, control_max_packet_size: u16) -> Line {
        assert_eq!(control_max_packet_size, PACKET);
        Line(self.0)
    }
}

impl Line {
    fn answer(&self, r: Reply) {
        let mut w = self.0.borrow_mut();
        // The computer has asked something else meanwhile.
        if !w.events.iter().any(|e| matches!(e, Event::Setup(_) | Event::Reset(_))) {
            w.reply = Some(r);
        }
    }
}

impl Bus for Line {
    async fn enable(&mut self) {
        self.0.borrow_mut().is_on = true;
    }
    async fn disable(&mut self) {
        *self.0.borrow_mut() = Wire::default();
    }
    async fn poll(&mut self) -> Event {
        until(|| self.0.borrow_mut().events.pop_front()).await
    }
    fn control_max_packet_size(&self) -> usize {
        PACKET.into()
    }
    async fn control_data_out(&mut self, _: &mut [u8]) -> Result<usize, EndpointError> {
        unreachable!("no request has data from the computer")
    }
    async fn control_data_in(&mut self, data: &[u8], _: bool) -> Result<(), EndpointDisabledError> {
        self.answer(Reply::Data(data.to_vec()));
        Ok(())
    }
    async fn control_accept(&mut self) {
        self.answer(Reply::Data(Vec::new()));
    }
    async fn control_reject(&mut self) {
        self.answer(Reply::Stall);
    }
    async fn control_accept_set_address(&mut self, addr: u8) {
        self.0.borrow_mut().address = addr;
        self.control_accept().await;
    }
    async fn endpoint_set_enabled(&mut self, a: EndpointAddress, enabled: bool) {
        self.0.borrow_mut().ways[of(a.direction())] = Way { is_open: enabled, ..Way::default() };
    }
    fn endpoint_is_enabled(&mut self, a: EndpointAddress) -> bool {
        self.0.borrow().ways[of(a.direction())].is_open
    }
    async fn endpoint_set_stalled(&mut self, a: EndpointAddress, stalled: bool) {
        self.0.borrow_mut().ways[of(a.direction())].is_stalled = stalled;
    }
    fn endpoint_is_stalled(&mut self, a: EndpointAddress) -> bool {
        self.0.borrow().ways[of(a.direction())].is_stalled
    }
    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        Err(Unsupported)
    }
}

impl End {
    fn way<T>(&self, f: impl FnOnce(&mut Way) -> T) -> T {
        f(&mut self.0.borrow_mut().ways[of(self.1.addr.direction())])
    }
}

impl Endpoint for End {
    fn info(&self) -> EndpointInfo {
        self.1
    }
    async fn wait_enabled(&mut self) {
        until(|| self.way(|w| w.is_open.then_some(()))).await;
    }
    fn is_enabled(&self) -> bool {
        self.way(|w| w.is_open)
    }
    async fn set_stalled(&mut self, stalled: bool) {
        self.way(|w| {
            w.is_stalled = stalled;
            w.packets.clear();
        });
    }
    fn is_stalled(&self) -> bool {
        self.way(|w| w.is_stalled)
    }
}

impl EndpointOut for End {
    async fn read_transfer(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        let mut n = 0;
        while n < buf.len() {
            let p = until(|| {
                self.way(|w| if w.is_open { w.packets.pop_front().map(Ok) } else { Some(Err(EndpointError::Disabled)) })
            })
            .await?;
            let to = buf.get_mut(n..n + p.len()).ok_or(EndpointError::BufferOverflow)?;
            to.copy_from_slice(&p);
            n += p.len();
            if p.len() < PACKET.into() {
                break;
            }
        }
        Ok(n)
    }
}

impl EndpointIn for End {
    async fn write_transfer(&mut self, data: &[u8], needs_zlp: bool) -> Result<(), EndpointError> {
        let whole = data.len().is_multiple_of(usize::from(PACKET));
        for p in data.chunks(PACKET.into()).chain((data.is_empty() || needs_zlp && whole).then_some(&[][..])) {
            until(|| {
                self.way(|w| match (w.is_open, w.packets.len() < HELD) {
                    (false, _) => Some(Err(EndpointError::Disabled)),
                    (true, true) => {
                        w.packets.push_back(p.to_vec());
                        Some(Ok(()))
                    }
                    (true, false) => None,
                })
            })
            .await?;
        }
        Ok(())
    }
}

/// Why something did not work, from the computer's side.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trouble {
    /// The device is not there any more.
    Gone,
    /// It does not want that.
    Stall,
    /// It does not answer.
    Silence,
    /// Its answer makes no sense.
    Nonsense,
    /// The drive could not do it: key, code and qualifier.
    Failed([u8; 3]),
}

/// An answer to a command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Answer {
    pub tag: u32,
    /// Bytes that did not come or were not used.
    pub missing: u32,
    pub status: u8,
}

/// The computer.
pub struct Computer {
    wire: Shared,
    tag: u32,
    /// So often it looks for an answer before it gives up.
    pub patience: u32,
}

impl Computer {
    /// Whether it sees the device.
    #[must_use]
    pub fn sees(&self) -> bool {
        self.wire.borrow().is_on
    }

    async fn wait<T>(&self, mut f: impl FnMut(&mut Wire) -> Option<Result<T, Trouble>>) -> Result<T, Trouble> {
        let mut left = self.patience;
        until(|| {
            let mut w = self.wire.borrow_mut();
            if !w.is_on {
                return Some(Err(Trouble::Gone));
            }
            left -= 1;
            f(&mut w).or((left == 0).then_some(Err(Trouble::Silence)))
        })
        .await
    }

    /// Resets the bus, at any time.
    pub fn reset(&mut self) {
        let mut w = self.wire.borrow_mut();
        (w.reply, w.address) = (None, 0);
        w.ways = Default::default();
        w.events.clear();
        w.events.push_back(Event::Reset(Speed::Full));
    }

    /// It goes to sleep, or wakes up.
    pub fn sleep(&mut self, asleep: bool) {
        self.wire.borrow_mut().events.push_back(if asleep { Event::Suspend } else { Event::Resume });
    }

    /// A control request, and what came back.
    pub async fn control(
        &mut self,
        kind: u8,
        number: u8,
        value: u16,
        index: u16,
        len: u16,
    ) -> Result<Vec<u8>, Trouble> {
        let ([v, w], [i, j], [l, m]) = (value.to_le_bytes(), index.to_le_bytes(), len.to_le_bytes());
        {
            let mut wire = self.wire.borrow_mut();
            wire.reply = None;
            wire.events.push_back(Event::Setup([kind, number, v, w, i, j, l, m]));
        }
        self.wait(|w| {
            Some(match w.reply.take()? {
                Reply::Data(d) if d.len() > len.into() => Err(Trouble::Nonsense),
                Reply::Data(d) => Ok(d),
                Reply::Stall => Err(Trouble::Stall),
            })
        })
        .await
    }

    /// Finds the device and begins to use it, as Linux does. Returns the
    /// configuration and the texts.
    pub async fn attach(&mut self) -> Result<(Vec<u8>, Vec<std::string::String>), Trouble> {
        self.reset();
        let first = self.control(0x80, 6, 0x100, 0, 64).await?;
        self.control(0, 5, 7, 0, 0).await?;
        if first.len() != 18 || self.wire.borrow().address != 7 {
            return Err(Trouble::Nonsense);
        }
        let head = self.control(0x80, 6, 0x200, 0, 9).await?;
        let config = self.control(0x80, 6, 0x200, 0, u16::from_le_bytes([head[2], head[3]])).await?;
        let mut texts = Vec::new();
        for i in &first[14..17] {
            let t = self.control(0x80, 6, 0x300 | u16::from(*i), 0x409, 255).await?;
            if usize::from(t[0]) != t.len() || t[1] != 3 {
                return Err(Trouble::Nonsense);
            }
            let units: Vec<u16> = t[2..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            texts.push(std::string::String::from_utf16(&units).map_err(|_| Trouble::Nonsense)?);
        }
        self.control(0, 9, 1, 0, 0).await?;
        Ok((config, texts))
    }

    /// What a computer does when a drive has lost the thread: 5.3.4 of the
    /// standard.
    pub async fn start_anew(&mut self) -> Result<(), Trouble> {
        self.control(0x21, 0xFF, 0, 0, 0).await?;
        for way in [0x81, 0x01] {
            self.control(2, 1, 0, way, 0).await?;
        }
        Ok(())
    }

    /// Sends bytes as they are, the last packet as short as it is.
    pub async fn send(&mut self, data: &[u8]) -> Result<(), Trouble> {
        for p in data.chunks(PACKET.into()) {
            self.wait(|w| {
                let way = &mut w.ways[1];
                if way.is_stalled {
                    return Some(Err(Trouble::Stall));
                }
                (way.is_open && way.packets.len() < HELD).then(|| {
                    way.packets.push_back(p.to_vec());
                    Ok(())
                })
            })
            .await?;
        }
        Ok(())
    }

    /// Gets up to so many bytes, or less if a packet is short.
    pub async fn get(&mut self, len: usize) -> Result<Vec<u8>, Trouble> {
        let mut all = Vec::new();
        while all.len() < len {
            let p = self
                .wait(|w| {
                    let way = &mut w.ways[0];
                    if way.is_stalled { Some(Err(Trouble::Stall)) } else { way.packets.pop_front().map(Ok) }
                })
                .await?;
            all.extend_from_slice(&p);
            if all.len() > len {
                return Err(Trouble::Nonsense);
            }
            if p.len() < PACKET.into() {
                break;
            }
        }
        Ok(all)
    }

    /// The 31 bytes of a command.
    pub fn wrap(&mut self, block: &[u8], len: u32, is_in: bool) -> Vec<u8> {
        self.tag = self.tag.wrapping_add(0x0101);
        let mut b = Vec::from(*b"USBC");
        b.extend(self.tag.to_le_bytes());
        b.extend(len.to_le_bytes());
        b.extend([if is_in { 0x80 } else { 0 }, 0, block.len() as u8]);
        b.extend(block);
        b.resize(31, 0);
        b
    }

    /// The answer to the last command.
    pub async fn answer(&mut self) -> Result<Answer, Trouble> {
        let a = self.get(PACKET.into()).await?;
        let word = |at: usize| u32::from_le_bytes([a[at], a[at + 1], a[at + 2], a[at + 3]]);
        if a.len() != 13 || !a.starts_with(b"USBS") || word(4) != self.tag || a[12] > 2 {
            return Err(Trouble::Nonsense);
        }
        Ok(Answer { tag: word(4), missing: word(8), status: a[12] })
    }

    /// A command with data from the drive: as much as wanted, whatever of it
    /// is good.
    pub async fn ask(&mut self, block: &[u8], len: u32) -> Result<(Vec<u8>, Answer), Trouble> {
        let c = self.wrap(block, len, true);
        self.send(&c).await?;
        let data = if len > 0 { self.get(len as usize).await? } else { Vec::new() };
        Ok((data, self.answer().await?))
    }

    /// A command with data for the drive.
    pub async fn give(&mut self, block: &[u8], data: &[u8]) -> Result<Answer, Trouble> {
        let c = self.wrap(block, data.len() as u32, false);
        self.send(&c).await?;
        self.send(data).await?;
        self.answer().await
    }

    /// Why the last command failed.
    pub async fn sense(&mut self) -> Result<[u8; 3], Trouble> {
        let (s, a) = self.ask(&[3, 0, 0, 0, 18, 0], 18).await?;
        if s.len() != 18 || a.status != 0 { Err(Trouble::Nonsense) } else { Ok([s[2], s[12], s[13]]) }
    }

    async fn good(&mut self, a: &Answer) -> Result<(), Trouble> {
        match (a.status, a.missing) {
            (0, 0) => Ok(()),
            (1, _) => Err(Trouble::Failed(self.sense().await?)),
            _ => Err(Trouble::Nonsense),
        }
    }

    /// A command without data.
    pub async fn order(&mut self, block: &[u8]) -> Result<(), Trouble> {
        let a = self.give(block, &[]).await?;
        self.good(&a).await
    }

    /// Lets go of the drive, as "eject" in a file manager.
    pub async fn eject(&mut self) -> Result<(), Trouble> {
        self.order(&[0x1E, 0, 0, 0, 0, 0]).await?;
        self.order(&[0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0]).await?;
        self.order(&[0x1B, 0, 0, 0, 2, 0]).await
    }

    /// The drive as a card, for a file system.
    pub async fn drive(&mut self) -> Result<Drive<'_>, Trouble> {
        let (c, a) = self.ask(&[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], 8).await?;
        self.good(&a).await?;
        if c[4..] != [0, 0, 2, 0] {
            return Err(Trouble::Nonsense);
        }
        Ok(Drive { sectors: u32::from_be_bytes([c[0], c[1], c[2], c[3]]) + 1, computer: self })
    }
}

/// See [`Computer::drive`].
pub struct Drive<'a> {
    computer: &'a mut Computer,
    sectors: u32,
}

/// READ or WRITE with a place and a number.
fn sectors(op: u8, lba: u32, n: u16) -> [u8; 10] {
    let ([a, b, c, d], [n, m]) = (lba.to_be_bytes(), n.to_be_bytes());
    [op, 0, a, b, c, d, 0, n, m, 0]
}

impl BlockDevice for Drive<'_> {
    type Error = Trouble;

    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), Trouble> {
        for (i, part) in buf.chunks_mut(240).enumerate() {
            let at = lba + i as u32 * 240;
            let (data, a) =
                self.computer.ask(&sectors(0x28, at, part.len() as u16), part.as_flattened().len() as u32).await?;
            self.computer.good(&a).await?;
            part.as_flattened_mut().copy_from_slice(&data);
        }
        Ok(())
    }

    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), Trouble> {
        for (i, part) in buf.chunks(240).enumerate() {
            let a = self
                .computer
                .give(&sectors(0x2A, lba + i as u32 * 240, part.len() as u16), part.as_flattened())
                .await?;
            self.computer.good(&a).await?;
        }
        Ok(())
    }

    fn sector_count(&self) -> u32 {
        self.sectors
    }
}

const _: () = assert!(SECTOR_SIZE.is_multiple_of(PACKET as usize));
