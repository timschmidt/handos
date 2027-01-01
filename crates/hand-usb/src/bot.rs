//! Bulk-Only Transport: a command of 31 bytes, its data, an answer of 13.
//!
//! Sectors go through the two halves of a buffer. While one is on its way over
//! USB, the card fills or takes the other. If the computer reads on where it
//! has stopped, the next half is there already.

use crate::PACKET;
use crate::scsi::{Plan, Scsi, Sense, Unit};
use crate::session::Progress;
use core::cell::Cell;
use embassy_futures::join::join;
use embassy_usb_driver::{EndpointError, EndpointIn, EndpointOut};
use hand_fs::{BlockDevice, SECTOR_SIZE, Sector};

const COMMAND: u32 = 0x4342_5355;
const ANSWER: u32 = 0x5342_5355;
/// Bytes of a command, and of the answer.
const COMMAND_LEN: usize = 31;
const ANSWER_LEN: usize = 13;

/// A command block wrapper.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Command {
    pub tag: u32,
    /// Bytes that the computer wants to send or get.
    pub len: u32,
    /// It wants to get them.
    pub is_in: bool,
    pub unit: u8,
    block: [u8; 16],
    block_len: u8,
}

impl Command {
    /// None if it is no command, or one that means nothing.
    #[must_use]
    pub fn parse(b: &[u8]) -> Option<Self> {
        let b: &[u8; COMMAND_LEN] = b.try_into().ok()?;
        let word = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        let (flags, unit, block_len) = (b[12], b[13], b[14]);
        let fits = flags & 0x7F == 0 && unit < 16 && (1..=16).contains(&block_len);
        if word(0) != COMMAND || !fits {
            return None;
        }
        let mut block = [0; 16];
        block.copy_from_slice(&b[15..]);
        Some(Self { tag: word(4), len: word(8), is_in: flags != 0, unit, block, block_len })
    }

    fn block(&self) -> &[u8] {
        &self.block[..usize::from(self.block_len).min(16)]
    }
}

/// How a command has ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Status {
    Good = 0,
    Failed = 1,
    /// The computer and we do not mean the same data. It starts us anew then.
    Confused = 2,
}

fn answer(tag: u32, missing: u32, status: Status) -> [u8; ANSWER_LEN] {
    let mut a = [0; ANSWER_LEN];
    a[..4].copy_from_slice(&ANSWER.to_le_bytes());
    a[4..8].copy_from_slice(&tag.to_le_bytes());
    a[8..12].copy_from_slice(&missing.to_le_bytes());
    a[12] = status as u8;
    a
}

/// What [`Bot::serve`] met.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Served {
    /// A command, and it was answered.
    Answered,
    /// Something that is no command. Both ways have to be closed until the
    /// computer starts us anew (6.6.1 of the standard): what comes next could be
    /// data that looks like a command.
    Nonsense,
    /// A command, but it is too late for it. Nothing was done.
    Over,
}

/// What became of a command and its data.
#[derive(Clone, Copy)]
struct Done {
    status: Status,
    /// Bytes that went over the bus, and those of them that are good.
    moved: u32,
    good: u32,
    /// The computer ended its data early.
    is_short: bool,
}

impl Done {
    /// Without data.
    fn only(status: Status) -> Self {
        Self { status, moved: 0, good: 0, is_short: false }
    }
}

/// A command for so many sectors fits what the computer says of its data.
fn fits(count: u32, len: u32) -> bool {
    u64::from(count) * SECTOR_SIZE as u64 <= u64::from(len)
}

/// Bytes of so many sectors, for which [`fits`] is true.
fn bytes(count: u32) -> u32 {
    count.saturating_mul(SECTOR_SIZE as u32)
}

/// The drive.
pub struct Bot<'a, I, O, B> {
    to_host: I,
    from_host: O,
    card: B,
    unit: Unit,
    scsi: Scsi,
    buf: &'a mut [Sector],
    /// These are read already: the first of them, and in which half.
    ahead: Option<(u32, usize)>,
    /// Behind the last ones that were read.
    next: u32,
    progress: &'a Cell<Progress>,
}

impl<'a, I: EndpointIn, O: EndpointOut, B: BlockDevice> Bot<'a, I, O, B> {
    /// `buf` has at least two sectors; with less, nothing can be read.
    pub fn new(
        to_host: I,
        from_host: O,
        card: B,
        unit: Unit,
        buf: &'a mut [Sector],
        progress: &'a Cell<Progress>,
    ) -> Self {
        Self { to_host, from_host, card, unit, scsi: Scsi::new(), buf, ahead: None, next: u32::MAX, progress }
    }

    fn note(&self, f: impl FnOnce(&mut Progress)) {
        let mut p = self.progress.get();
        f(&mut p);
        self.progress.set(p);
    }

    /// Closes both ways: after [`Served::Nonsense`].
    pub async fn close(&mut self) {
        self.from_host.set_stalled(true).await;
        self.to_host.set_stalled(true).await;
    }

    /// The computer starts us anew. What was read ahead may be half there.
    pub fn forget(&mut self) {
        self.ahead = None;
    }

    /// What was written has to be on the card.
    pub async fn sync(&mut self) {
        if self.card.sync().await.is_err() {
            self.note(|p| p.errors += 1);
        }
    }

    /// Waits for one command and does it.
    ///
    /// # Errors
    /// The bus is gone, or was reset.
    pub async fn serve(&mut self) -> Result<Served, EndpointError> {
        let mut b = [0; PACKET as usize];
        self.note(|p| p.is_resting = true);
        let n = self.from_host.read_transfer(&mut b).await;
        if self.progress.get().is_ending {
            return Ok(Served::Over);
        }
        self.note(|p| p.is_resting = false);
        let Some(c) = Command::parse(&b[..n?]) else { return Ok(Served::Nonsense) };
        self.note(|p| p.commands = p.commands.wrapping_add(1));
        let plan = if c.unit == 0 {
            self.scsi.command(&self.unit, c.block())
        } else {
            self.scsi.set_sense(Sense::NO_SUCH_UNIT);
            Plan::Fail
        };
        let done = match plan {
            Plan::Done | Plan::Send([]) => Done::only(Status::Good),
            Plan::Fail => Done::only(Status::Failed),
            Plan::Sync => {
                let status = if self.card.sync().await.is_ok() {
                    Status::Good
                } else {
                    self.scsi.set_sense(Sense::WRITE_ERROR);
                    Status::Failed
                };
                Done::only(status)
            }
            Plan::Send(data) if c.is_in && c.len > 0 => {
                let n = data.len().min(c.len as usize);
                self.to_host.write_transfer(&data[..n], false).await?;
                Done { moved: n as u32, good: n as u32, ..Done::only(Status::Good) }
            }
            Plan::Read { lba, count } if c.is_in && fits(count, c.len) => self.read(lba, count).await?,
            Plan::Write { lba, count } if !c.is_in && fits(count, c.len) => self.write(lba, count).await?,
            Plan::Send(_) | Plan::Read { .. } | Plan::Write { .. } => Done::only(Status::Confused),
        };
        let is_ejected = self.scsi.is_ejected;
        self.note(|p| {
            p.is_ejected = is_ejected;
            p.errors += u32::from(done.status == Status::Confused);
        });
        // The computer has its turn with the data to the end, or it would take
        // the answer for data. A packet that is not full is the end as well.
        let rest = c.len.saturating_sub(done.moved);
        if rest > 0 && c.is_in && done.moved % u32::from(PACKET) == 0 {
            self.fill_up(rest).await?;
        } else if rest > 0 && !c.is_in && !done.is_short {
            self.swallow(rest).await?;
        }
        let a = answer(c.tag, c.len.saturating_sub(done.good), done.status);
        self.to_host.write_transfer(&a, false).await?;
        Ok(Served::Answered)
    }

    /// Zeros in place of data that we do not have.
    async fn fill_up(&mut self, mut rest: u32) -> Result<(), EndpointError> {
        const ZEROS: [u8; 4 * PACKET as usize] = [0; 4 * PACKET as usize];
        while rest > 0 {
            let n = ZEROS.len().min(rest as usize);
            self.to_host.write_transfer(&ZEROS[..n], false).await?;
            rest -= n as u32;
        }
        Ok(())
    }

    /// Takes data that we cannot use, up to the computer's last packet.
    async fn swallow(&mut self, mut rest: u32) -> Result<(), EndpointError> {
        self.ahead = None;
        while rest > 0 {
            // A whole packet always has room, also if the computer sends more than it said.
            let n = (rest as usize).min(self.buf.len() * SECTOR_SIZE);
            let room = n.next_multiple_of(usize::from(PACKET));
            let Some(to) = self.buf.as_flattened_mut().get_mut(..room) else { return Err(EndpointError::Disabled) };
            if self.from_host.read_transfer(to).await? < n || n == 0 {
                break;
            }
            rest -= n as u32;
        }
        Ok(())
    }

    /// Sectors in one half of the buffer.
    fn half(&self) -> u32 {
        (self.buf.len() / 2) as u32
    }

    /// Of one half the first `n` sectors, and the same of the other half.
    fn halves(buf: &mut [Sector], which: usize, n: u32, m: u32) -> (&mut [Sector], &mut [Sector]) {
        let (a, b) = buf.split_at_mut(buf.len() / 2);
        let (this, other) = if which == 0 { (a, b) } else { (b, a) };
        (&mut this[..n as usize], &mut other[..m as usize])
    }

    async fn read(&mut self, first: u32, count: u32) -> Result<Done, EndpointError> {
        let half = self.half();
        if half == 0 {
            return Ok(Done::only(Status::Confused));
        }
        let goes_on = first == self.next;
        self.next = first.saturating_add(count);
        let mut n = count.min(half);
        let mut which = match self.ahead.take() {
            Some((at, which)) if at == first => which,
            _ => {
                let (to, _) = Self::halves(self.buf, 0, n, 0);
                if self.card.read(first, to).await.is_err() {
                    return Ok(self.failed(0, false));
                }
                0
            }
        };
        let mut done = 0;
        loop {
            let next = first + done + n;
            let rest = count - done - n;
            // Behind the last one comes what the computer will want next, if
            // it reads on. For one that jumps about that would be wasted.
            let is_ahead = rest == 0 && goes_on && u64::from(next) + u64::from(half) <= self.unit.sectors.into();
            let m = if is_ahead { half } else { rest.min(half) };
            let (now, then) = Self::halves(self.buf, which, n, m);
            let sending = self.to_host.write_transfer(now.as_flattened(), false);
            let is_read = if m > 0 {
                let (sent, read) = join(sending, self.card.read(next, then)).await;
                sent?;
                read.is_ok()
            } else {
                sending.await?;
                true
            };
            done += n;
            self.note(|p| p.read += u64::from(n) * SECTOR_SIZE as u64);
            which ^= 1;
            if rest == 0 {
                // If it failed, it is read again when somebody wants it.
                self.ahead = (is_ahead && is_read).then_some((next, which));
                return Ok(Done { moved: bytes(done), good: bytes(done), ..Done::only(Status::Good) });
            }
            if !is_read {
                return Ok(self.failed(done, false));
            }
            n = m;
        }
    }

    async fn write(&mut self, first: u32, count: u32) -> Result<Done, EndpointError> {
        self.ahead = None;
        let half = self.half();
        if half == 0 {
            return Ok(Done::only(Status::Confused));
        }
        let short = |done: u32, got: usize| {
            let moved = bytes(done) + got as u32;
            Done { status: Status::Confused, moved, good: bytes(done), is_short: true }
        };
        let (mut n, mut which, mut done) = (count.min(half), 0, 0);
        // Sectors that are on the card, after it has failed.
        let mut stored = None;
        let (to, _) = Self::halves(self.buf, which, n, 0);
        let got = self.from_host.read_transfer(to.as_flattened_mut()).await?;
        if got < bytes(n) as usize {
            return Ok(short(0, got));
        }
        loop {
            let m = (count - done - n).min(half);
            let (now, then) = Self::halves(self.buf, which, n, m);
            let card = &mut self.card;
            // After a failure the rest of the data is taken and dropped.
            let writing = async { stored.is_some() || card.write(first + done, now).await.is_ok() };
            let (got, is_written) = if m > 0 {
                let (got, w) = join(self.from_host.read_transfer(then.as_flattened_mut()), writing).await;
                (got?, w)
            } else {
                (0, writing.await)
            };
            if !is_written {
                stored = Some(done);
            }
            done += n;
            if stored.is_none() {
                self.note(|p| p.written += u64::from(n) * SECTOR_SIZE as u64);
            }
            if got < bytes(m) as usize {
                return Ok(short(stored.unwrap_or(done), got));
            }
            if m == 0 {
                return Ok(match stored {
                    Some(stored) => Done { moved: bytes(count), ..self.failed(stored, true) },
                    None => Done { moved: bytes(count), good: bytes(count), ..Done::only(Status::Good) },
                });
            }
            n = m;
            which ^= 1;
        }
    }

    /// The card failed behind so many good sectors.
    fn failed(&mut self, good: u32, is_write: bool) -> Done {
        self.scsi.set_sense(if is_write { Sense::WRITE_ERROR } else { Sense::READ_ERROR });
        self.note(|p| p.errors += 1);
        Done { moved: bytes(good), good: bytes(good), ..Done::only(Status::Failed) }
    }
}
