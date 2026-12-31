//! Stands between the controller and the host stack, and lets through only what
//! the host stack needs and can bear.
//!
//! | From the controller | Goes to |
//! |---|---|
//! | answers to commands, begin and end of a connection, encryption | the host |
//! | adverts | [`Guard::advert`] |
//! | attribute protocol | [`Guard::ask`], [`Guard::report`], or nowhere |
//! | pairing | the host, whole messages of the right length, and only while the owner pairs |
//! | wishes for the times of the connection | the host, if they are whole |
//! | everything else | nowhere |
//!
//! A message can come in pieces; it goes on as one. Nothing that arrives makes
//! this wait, take memory or panic. An answer counts only if it was asked for,
//! and a [`Report`] only while the link is encrypted and the door is open for the
//! place that it comes from.
//!
//! Messages of the attribute protocol go out past the host as well. The
//! controller tells how many packets it has sent; ours are taken from that
//! before the host counts, and there are always [`OURS`] places kept for them.

use crate::advert::Advert;
use crate::trace::note;
use bt_hci_transport::{PacketKind, PacketToController, PacketToHost, ReadHciError, Transport};
use core::cell::RefCell;
use core::convert::Infallible;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use embedded_io::{Read, ReadExactError, Write};

const ATT: u16 = 4;
const SIGNALS: u16 = 5;
const PAIRING: u16 = 6;

/// The longest message of the attribute protocol that is accepted.
pub const LONGEST: usize = 247;
/// Without the exchange that nobody has to agree to, one is no longer than
/// this. So what we send always fits into one packet.
const SHORT: usize = 23;
/// Packets of ours that the controller may have at a time.
const OURS: u16 = 2;
/// Of a connection: head, length and channel.
const HEAD: usize = 4;

/// So many places can send keys.
pub const INPUTS: usize = hand_hid::map::MAX_REPORTS;

/// The connection has ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lost;

/// Something that the keyboard told by itself.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Report {
    /// The place that it comes from.
    pub handle: u16,
    len: u8,
    data: [u8; hand_hid::map::MAX_REPORT],
}

impl Report {
    #[must_use]
    pub fn data(&self) -> &[u8] {
        self.data.get(..self.len.into()).unwrap_or_default()
    }
}

impl core::fmt::Debug for Report {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("a report")
    }
}

/// A packet as it comes from the controller, without its kind: only events and
/// data of connections.
struct Raw {
    kind: PacketKind,
    len: usize,
}

/// The longest: an event, or what fits into the buffers of our controllers.
const PACKET: usize = 259;

impl Raw {
    /// How long its head is, and where in that the length stands.
    fn head<E: embedded_io::Error>(kind: PacketKind) -> Result<usize, ReadHciError<E>> {
        match kind {
            PacketKind::Event => Ok(2),
            PacketKind::AclData => Ok(4),
            _ => Err(ReadHciError::InvalidValue),
        }
    }

    fn rest(head: &[u8]) -> usize {
        match *head {
            [_, len] => len.into(),
            [_, _, a, b] => u16::from_le_bytes([a, b]).into(),
            _ => 0,
        }
    }
}

impl<'d> PacketToHost<'d> for Raw {
    fn read_hci<R: Read>(kind: PacketKind, data: &mut R, buf: &'d mut [u8]) -> Result<Self, ReadHciError<R::Error>> {
        let (head, rest) = buf.split_at_mut_checked(Self::head(kind)?).ok_or(ReadHciError::BufferTooSmall)?;
        data.read_exact(head)?;
        let len = Self::rest(head);
        data.read_exact(rest.get_mut(..len).ok_or(ReadHciError::BufferTooSmall)?)?;
        Ok(Self { kind, len: head.len() + len })
    }

    async fn read_hci_async<R: embedded_io_async::Read>(
        kind: PacketKind,
        data: &mut R,
        buf: &'d mut [u8],
    ) -> Result<Self, ReadHciError<R::Error>> {
        let (head, rest) = buf.split_at_mut_checked(Self::head(kind)?).ok_or(ReadHciError::BufferTooSmall)?;
        data.read_exact(head).await?;
        let len = Self::rest(head);
        data.read_exact(rest.get_mut(..len).ok_or(ReadHciError::BufferTooSmall)?).await?;
        Ok(Self { kind, len: head.len() + len })
    }
}

/// A packet of ours for the controller.
struct Ours<'a>(&'a [u8]);

impl PacketToController for Ours<'_> {
    const KIND: PacketKind = PacketKind::AclData;

    fn size(&self) -> usize {
        self.0.len()
    }

    fn write_hci<W: Write>(&self, mut writer: W) -> Result<(), W::Error> {
        writer.write_all(self.0)
    }

    async fn write_hci_async<W: embedded_io_async::Write>(&self, mut writer: W) -> Result<(), W::Error> {
        writer.write_all(self.0).await
    }
}

struct Gate {
    link: Option<u16>,
    encrypted: bool,
    /// See [`Guard::unknown`].
    unknown: bool,
    /// See [`Guard::never_was`].
    never: bool,
    pairing: bool,
    /// Zero is no place.
    door: [u16; INPUTS],
    /// A message that comes in pieces: length, channel, content.
    whole: [u8; HEAD + LONGEST],
    have: usize,
    /// As long it is to be. Zero for none, or one that is not wanted.
    want: usize,
    /// What was asked, by its first byte.
    asked: Option<u8>,
    answer: [u8; LONGEST],
    answered: usize,
    /// What the other side asked, answered: one at a time, as the protocol
    /// says. Who asks more gets one answer.
    owed: Option<([u8; 5], usize)>,
    confirm: bool,
    /// Packets that the controller has not reported as sent.
    ours: u16,
}

impl Gate {
    const fn new() -> Self {
        Self {
            link: None,
            encrypted: false,
            unknown: false,
            never: false,
            pairing: false,
            door: [0; INPUTS],
            whole: [0; HEAD + LONGEST],
            have: 0,
            want: 0,
            asked: None,
            answer: [0; LONGEST],
            answered: 0,
            owed: None,
            confirm: false,
            ours: 0,
        }
    }
}

/// What came of a packet, for whoever waits.
#[derive(Default)]
struct Came {
    /// So long is what the host gets, from the start of the buffer.
    pass: Option<(PacketKind, usize)>,
    answer: bool,
    owed: bool,
    sent: bool,
    began: bool,
    ended: bool,
    adverts: bool,
    report: Option<Report>,
}

fn le(b: &[u8]) -> u16 {
    match *b {
        [a, b, ..] => u16::from_le_bytes([a, b]),
        _ => 0,
    }
}

impl Gate {
    fn close(&mut self) {
        (self.link, self.encrypted, self.pairing, self.door) = (None, false, false, [0; INPUTS]);
        (self.have, self.want, self.asked, self.answered) = (0, 0, None, 0);
        (self.owed, self.confirm, self.ours) = (None, false, 0);
    }

    /// `p` begins with the head of the packet and is as long as that says.
    fn event(&mut self, p: &mut [u8]) -> Came {
        let mut came = Came::default();
        let all = p.len();
        let Some((&mut [code, _], data)) = p.split_first_chunk_mut::<2>() else { return came };
        let mut pass = false;
        match (code, &*data) {
            (0x3e, [sub @ (1 | 10), status, ..]) => note(code, *sub, *status),
            (0x05, [status, _, _, why]) => note(code, *status, *why),
            (0x08, [status, _, _, on]) | (0x59, [status, _, _, on, _]) => note(code, *status, *on),
            // Orders that take a while: which, by the lower half of its number.
            (0x0f, [status, _, which, _]) => note(code, *status, *which),
            _ => {}
        }
        match (code, &mut *data) {
            // Adverts.
            (0x3e, [2, ..]) => came.adverts = true,
            // A connection, by the old event or the new one.
            (0x3e, d) if matches!((d.first(), d.len()), (Some(1), 19) | (Some(10), 31)) => {
                pass = true;
                came.began = self.begins(d);
            }
            // Other times, lengths or ways of sending.
            (0x3e, d @ [3, ..]) => pass = d.len() == 10,
            (0x3e, d @ [7, ..]) => pass = d.len() == 11,
            (0x3e, d @ [12, ..]) => pass = d.len() == 6,
            (0x05, d) if d.len() == 4 => {
                pass = true;
                if d[0] == 0 && Some(le(&d[1..])) == self.link {
                    // One with another key than ours cannot be understood.
                    let unknown = self.unknown || !self.encrypted && matches!(d[3], 0x05 | 0x06 | 0x3d);
                    self.close();
                    self.unknown = unknown;
                    self.never = d[3] == 0x3e;
                    came.ended = true;
                }
            }
            (0x08, d @ [_, _, _, _]) => {
                pass = true;
                d[3] = u8::from(d[3] != 0);
                // Refused, or it has no key.
                if matches!(d[0], 0x05 | 0x06) && Some(le(&d[1..])) == self.link {
                    (self.unknown, came.ended) = (true, true);
                }
                self.secured(d[0] == 0 && d[3] != 0, le(&d[1..]));
            }
            // The same with the length of the key, which the host does not know.
            (0x59, &mut [status, a, b, on, _]) => {
                self.secured(status == 0 && on != 0, u16::from_le_bytes([a, b]));
                p[..6].copy_from_slice(&[0x08, 4, status, a, b, u8::from(on != 0)]);
                came.pass = Some((PacketKind::Event, 6));
            }
            (0x30, d @ [_, _, _]) => {
                pass = true;
                // The old key does not hold any more, and the new one failed.
                if d[0] != 0 {
                    self.secured(false, le(&d[1..]));
                }
            }
            (0x0e, d) => {
                pass = true;
                // So many buffers for data there are: ours are not the host's.
                if let [_, 0x02, 0x20, 0, _, _, n] = d
                    && *n >= 4
                {
                    *n -= OURS as u8;
                }
            }
            (0x0f, _) => pass = true,
            (0x13, d) => {
                let mut sent = 0;
                if let Some((n, rest)) = d.split_first() {
                    let of_link =
                        rest.as_chunks::<4>().0.iter().take(usize::from(*n)).filter(|e| Some(le(*e)) == self.link);
                    sent = of_link.fold(0u16, |a, e| a.saturating_add(le(&e[2..])));
                }
                let ours = sent.min(self.ours);
                self.ours -= ours;
                came.sent = ours > 0;
                if let (Some(link), theirs @ 1..) = (self.link, sent - ours)
                    && let Some(to) = p.first_chunk_mut::<7>()
                {
                    let ([a, b], [c, d]) = (link.to_le_bytes(), theirs.to_le_bytes());
                    *to = [0x13, 5, 1, a, b, c, d];
                    came.pass = Some((PacketKind::Event, 7));
                }
            }
            _ => {}
        }
        if pass {
            came.pass = Some((PacketKind::Event, all));
        }
        came
    }

    fn begins(&mut self, d: &[u8]) -> bool {
        // Somebody who came by himself is nobody that we know: we do not tell
        // that we are here, so there is none. The host refuses a second one.
        let new = d[1] == 0 && self.link.is_none();
        if new {
            self.close();
            (self.unknown, self.never) = (false, false);
            self.link = Some(le(&d[2..]));
        }
        new
    }

    fn secured(&mut self, on: bool, link: u16) {
        if Some(link) == self.link {
            self.encrypted = on;
            if !on {
                self.door = [0; INPUTS];
            }
        }
    }

    /// As [`event`](Self::event). What goes on is written over `p`, which must be
    /// long enough for each message of a pairing.
    fn data(&mut self, buf: &mut [u8], len: usize) -> Came {
        let came = Came::default();
        let Some((head, piece)) = buf.get(..len).and_then(|p| p.split_first_chunk::<4>()) else { return came };
        let head = le(head);
        if Some(head & 0xfff) != self.link {
            return came;
        }
        match head >> 12 {
            // The first piece of a message.
            0 | 2 => {
                (self.have, self.want) = (0, 0);
                let Some((start, _)) = piece.split_first_chunk::<HEAD>() else { return came };
                let long = usize::from(le(start));
                let most = match le(&start[2..]) {
                    ATT => LONGEST,
                    SIGNALS => 12,
                    PAIRING if self.pairing => 65,
                    _ => 0,
                };
                if long == 0 || long > most {
                    return came;
                }
                self.want = HEAD + long;
            }
            1 if self.want > 0 => {}
            _ => return came,
        }
        let end = self.have + piece.len();
        if end > self.want {
            (self.have, self.want) = (0, 0);
            return came;
        }
        if let Some(to) = self.whole.get_mut(self.have..end) {
            to.copy_from_slice(piece);
        }
        self.have = end;
        if self.have < self.want {
            return came;
        }
        (self.have, self.want) = (0, 0);
        self.message(end, buf)
    }

    fn message(&mut self, len: usize, buf: &mut [u8]) -> Came {
        let mut came = Came::default();
        let whole = self.whole;
        let Some((head, data)) = whole.get(..len).and_then(|w| w.split_first_chunk::<HEAD>()) else { return came };
        let pass = match le(&head[2..]) {
            ATT => {
                self.attribute(data, &mut came);
                false
            }
            // It wishes other times for the connection.
            SIGNALS => matches!(data, [0x12, _, 8, 0, ..]) && data.len() == 12,
            // A keyboard that wants to be asked first, or to begin by itself, is
            // not listened to: the owner begins.
            PAIRING => {
                note(0xf0, data[0], data.get(1).copied().unwrap_or(0) * u8::from(data[0] == 5));
                let right = match data[0] {
                    0x02 => 7,
                    0x03 | 0x04 | 0x06 | 0x08 | 0x0a | 0x0d => 17,
                    0x05 => 2,
                    0x07 => 11,
                    0x09 => 8,
                    0x0c => 65,
                    _ => 0,
                };
                data.len() == right
            }
            _ => false,
        };
        let all = 4 + len;
        if let (true, Some(link), Some(to)) = (pass, self.link, buf.get_mut(..all)) {
            to[..2].copy_from_slice(&(link | 0x2000).to_le_bytes());
            to[2..4].copy_from_slice(&(len as u16).to_le_bytes());
            to[4..].copy_from_slice(&whole[..len]);
            came.pass = Some((PacketKind::AclData, all));
        }
        came
    }

    fn attribute(&mut self, data: &[u8], came: &mut Came) {
        let Some((&what, rest)) = data.split_first() else { return };
        match what {
            // What it tells by itself, without and with a confirmation.
            0x1b | 0x1d => {
                let Some((handle, value)) = rest.split_first_chunk::<2>() else { return };
                if what == 0x1d {
                    (self.confirm, came.owed) = (true, true);
                }
                let handle = u16::from_le_bytes(*handle);
                let mut r = Report { handle, len: value.len() as u8, data: [0; _] };
                if self.encrypted
                    && handle != 0
                    && self.door.contains(&handle)
                    && let Some(to) = r.data.get_mut(..value.len())
                {
                    to.copy_from_slice(value);
                    came.report = Some(r);
                }
            }
            // An answer is one more than its question. An error says what it is
            // about.
            _ if self.asked.is_some_and(|a| what == a + 1 || (what == 1 && rest.len() == 4 && rest[0] == a)) => {
                self.asked = None;
                self.answered = data.len();
                self.answer[..data.len()].copy_from_slice(data);
                came.answer = true;
            }
            // Orders that want no answer, answers that nobody waits for, and
            // the confirmation of what we never tell.
            _ if what & 0x40 != 0 || what & 1 != 0 || what == 0x1e => {}
            0x02 if rest.len() == 2 => {
                self.owed = Some(([0x03, LONGEST as u8, 0, 0, 0], 3));
                came.owed = true;
            }
            // There is nothing here to be found.
            _ => {
                let about = rest.first_chunk::<2>().copied().unwrap_or_default();
                let why = match what {
                    0x04 | 0x06 | 0x08 | 0x10 => 0x0a,
                    0x0a | 0x0c | 0x12 => 0x01,
                    _ => 0x06,
                };
                self.owed = Some(([1, what, about[0], about[1], why], 5));
                came.owed = true;
            }
        }
    }
}

/// See the [module's](self) description. For one task: the host stack runs beside
/// whoever waits here.
pub struct Guard<T> {
    radio: T,
    gate: RefCell<Gate>,
    answer: Signal<NoopRawMutex, ()>,
    owed: Signal<NoopRawMutex, ()>,
    sent: Signal<NoopRawMutex, ()>,
    began: Signal<NoopRawMutex, ()>,
    ended: Signal<NoopRawMutex, ()>,
    sending: Mutex<NoopRawMutex, ()>,
    reports: Channel<NoopRawMutex, Report, 16>,
    adverts: Channel<NoopRawMutex, Advert, 8>,
}

impl<T: Transport> Guard<T> {
    pub const fn new(radio: T) -> Self {
        Self {
            radio,
            gate: RefCell::new(Gate::new()),
            answer: Signal::new(),
            owed: Signal::new(),
            sent: Signal::new(),
            began: Signal::new(),
            ended: Signal::new(),
            sending: Mutex::new(()),
            reports: Channel::new(),
            adverts: Channel::new(),
        }
    }

    /// Whether messages of a pairing go through, in and out. The next
    /// connection begins without.
    pub fn allow_pairing(&self, on: bool) {
        self.gate.borrow_mut().pairing = on;
    }

    /// From now on these places can send reports, until the encryption ends.
    pub fn open(&self, places: [u16; INPUTS]) {
        let mut g = self.gate.borrow_mut();
        if g.encrypted {
            g.door = places;
        }
    }

    /// This place as well, if there is room.
    pub fn open_too(&self, place: u16) {
        let mut g = self.gate.borrow_mut();
        if g.encrypted
            && !g.door.contains(&place)
            && let Some(free) = g.door.iter_mut().find(|p| **p == 0)
        {
            *free = place;
        }
    }

    pub fn is_encrypted(&self) -> bool {
        self.gate.borrow().encrypted
    }

    pub fn is_linked(&self) -> bool {
        self.link().is_some()
    }

    /// What the controller calls the connection.
    pub fn link(&self) -> Option<u16> {
        self.gate.borrow().link
    }

    /// Waits for a connection.
    pub async fn linked(&self) {
        while !self.is_linked() {
            self.began.wait().await;
        }
    }

    /// Waits until the other side shows that it does not know the key of this
    /// connection, or of the last one.
    pub async fn unknown(&self) {
        while !self.gate.borrow().unknown {
            self.ended.wait().await;
        }
    }

    /// Whether the last connection ended before the other side had said
    /// anything. That happens now and then, and one tries again. Says so once.
    pub fn never_was(&self) -> bool {
        core::mem::take(&mut self.gate.borrow_mut().never)
    }

    /// As [`unknown`](Self::unknown), as far as it is known now.
    pub fn is_unknown(&self) -> bool {
        self.gate.borrow().unknown
    }

    /// Waits until there is no connection.
    pub async fn ended(&self) {
        while self.is_linked() {
            self.ended.wait().await;
        }
    }

    /// The next one. Nobody waits for whoever listens: of too many, some are
    /// lost.
    pub async fn advert(&self) -> Advert {
        self.adverts.receive().await
    }

    /// The next one. Of too many, the oldest are lost: each tells everything
    /// that is held.
    pub async fn report(&self) -> Report {
        self.reports.receive().await
    }

    /// Asks the other side, and hands its answer to `read`: an error has 1 as
    /// its first byte. One question at a time. Whoever stops waiting must end
    /// the connection.
    pub async fn ask<R>(&self, question: &[u8], read: impl FnOnce(&[u8]) -> R) -> Result<R, Lost> {
        {
            let mut g = self.gate.borrow_mut();
            g.link.ok_or(Lost)?;
            g.asked = question.first().copied();
            g.answered = 0;
        }
        self.send(question).await?;
        loop {
            {
                let g = self.gate.borrow();
                g.link.ok_or(Lost)?;
                if g.answered > 0 {
                    return Ok(read(&g.answer[..g.answered]));
                }
            }
            self.answer.wait().await;
        }
    }

    /// Answers what the other side asks. To be run beside the host.
    pub async fn serve(&self) -> ! {
        loop {
            let (confirm, owed) = {
                let mut g = self.gate.borrow_mut();
                (core::mem::take(&mut g.confirm), g.owed.take())
            };
            if confirm {
                _ = self.send(&[0x1e]).await;
            }
            if let Some((data, len)) = owed {
                _ = self.send(&data[..len]).await;
            } else if !confirm {
                self.owed.wait().await;
            }
        }
    }

    /// Sends one message of the attribute protocol.
    async fn send(&self, data: &[u8]) -> Result<(), Lost> {
        let _turn = self.sending.lock().await;
        let link = loop {
            {
                let mut g = self.gate.borrow_mut();
                let link = g.link.ok_or(Lost)?;
                if g.ours < OURS {
                    g.ours += 1;
                    break link;
                }
            }
            self.sent.wait().await;
        };
        let mut p = [0; 4 + HEAD + SHORT];
        let len = data.len().min(SHORT);
        p[..2].copy_from_slice(&link.to_le_bytes());
        p[2..4].copy_from_slice(&((HEAD + len) as u16).to_le_bytes());
        p[4..6].copy_from_slice(&(len as u16).to_le_bytes());
        p[6..8].copy_from_slice(&ATT.to_le_bytes());
        p[8..8 + len].copy_from_slice(&data[..len]);
        self.radio.write(&Ours(&p[..8 + len])).await.map_err(|_| Lost)
    }

    fn wake(&self, came: &Came, event: &[u8]) {
        if came.adverts {
            // The code, the length, what it is, and how many.
            let mut rest = event.get(4..).unwrap_or_default();
            while let Some((a, more)) = Advert::read(rest) {
                rest = more;
                _ = self.adverts.try_send(a);
            }
        }
        if let Some(r) = came.report {
            if self.reports.is_full() {
                _ = self.reports.try_receive();
            }
            _ = self.reports.try_send(r);
        }
        if came.began {
            self.began.signal(());
        }
        if came.ended {
            self.reports.clear();
            self.ended.signal(());
        }
        if came.answer || came.ended {
            self.answer.signal(());
        }
        if came.sent || came.ended {
            self.sent.signal(());
        }
        if came.owed {
            self.owed.signal(());
        }
    }
}

/// The controller as the host stack sees it.
pub struct Radio<'a, T>(pub &'a Guard<T>);

impl<T: Transport> embedded_io::ErrorType for Radio<'_, T> {
    type Error = T::Error;
}

impl<T: Transport> Transport for Radio<'_, T>
where
    T::Error: From<ReadHciError<Infallible>>,
{
    async fn read<'a, P: PacketToHost<'a>>(&self, rx: &'a mut [u8]) -> Result<P, T::Error> {
        let mut raw = [0; PACKET];
        loop {
            let Raw { kind, len } = self.0.radio.read(&mut raw).await?;
            let came = match kind {
                PacketKind::Event => self.0.gate.borrow_mut().event(&mut raw[..len]),
                _ => self.0.gate.borrow_mut().data(&mut raw, len),
            };
            self.0.wake(&came, &raw[..len]);
            if let Some((kind, len)) = came.pass {
                return P::read_hci(kind, &mut &raw[..len], rx).map_err(|e| {
                    // A slice has no errors of its own.
                    let e: ReadHciError<Infallible> = match e {
                        ReadHciError::BufferTooSmall => ReadHciError::BufferTooSmall,
                        ReadHciError::Read(ReadExactError::UnexpectedEof) => {
                            ReadHciError::Read(ReadExactError::UnexpectedEof)
                        }
                        _ => ReadHciError::InvalidValue,
                    };
                    e.into()
                });
            }
        }
    }

    async fn write<P: PacketToController>(&self, tx: &P) -> Result<(), T::Error> {
        self.0.radio.write(tx).await
    }
}
