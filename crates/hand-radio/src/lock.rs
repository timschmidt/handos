//! What may reach the chip while HandOS only listens.
//!
//! [`ListenOnly`] has the bus and the select line of the radio, and nobody else has. It looks at every transfer before
//! the chip is selected, and lets one through only if it is one of [`RULES`], whole and with nothing behind it. All
//! else is refused, also what nobody has thought of: a list of what is dangerous could forget something.
//!
//! The chip takes one command each time it is selected, and the first byte says which. It sends after SetTx (0x83),
//! SetTxContinuousWave (0xD1) and SetTxInfinitePreamble (0xD2) only, or by itself after a channel activity detection
//! (SetCad, 0xC5) with an exit mode that asks for it. None of them is in the list, nor is what prepares sending: the
//! amplifier (0x95), power (0x8E), the packet to send (0x0E) and the detection's settings (0x88). Numbers and names are
//! those of the data sheet, chapter 13.

use embedded_hal_async::spi::{Error as SpiError, ErrorKind, ErrorType, Operation, SpiDevice};

/// One command as it may look on the bus.
struct Rule {
    op: u8,
    /// Bytes written, the command itself among them.
    writes: usize,
    /// Bytes read after them, at least and at most.
    reads: (usize, usize),
    /// What must be so about the bytes written.
    fits: fn(&[u8]) -> bool,
}

const fn set(op: u8, writes: usize, fits: fn(&[u8]) -> bool) -> Rule {
    Rule { op, writes, reads: (0, 0), fits }
}

const fn ask(op: u8, writes: usize, reads: usize) -> Rule {
    Rule { op, writes, reads: (reads, reads), fits: any }
}

fn any(_: &[u8]) -> bool {
    true
}

const RULES: [Rule; 24] = [
    // Questions change nothing.
    // GetIrqStatus, with the status byte in front.
    ask(0x12, 1, 3),
    // GetRxBufferStatus, GetPacketStatus, GetRssiInst, GetDeviceErrors.
    ask(0x13, 2, 2),
    ask(0x14, 2, 3),
    ask(0x15, 2, 1),
    ask(0x17, 2, 2),
    // GetStatus, and the same without an answer: that only wakes a sleeping chip.
    ask(0xC0, 1, 1),
    set(0xC0, 2, |b| b[1] == 0),
    // ReadRegister and ReadBuffer: any place.
    Rule { op: 0x1D, writes: 4, reads: (1, 16), fits: any },
    Rule { op: 0x1E, writes: 3, reads: (0, 255), fits: any },
    // ClearIrqStatus and ClearDeviceErrors forget marks.
    set(0x02, 3, any),
    set(0x07, 3, any),
    // SetDioIrqParams chooses what is recorded and what raises DIO1, a wire that only the processor looks at. Nothing
    // may be put on DIO2, which holds the antenna switch, nor on DIO3, which feeds the oscillator.
    set(0x08, 9, |b| b[5..] == [0; 4]),
    // SetStandby, on the chip's own oscillator: it ends whatever was going on.
    set(0x80, 2, |b| b[1] == 0),
    // SetRx and SetRxDutyCycle: listening. Both end in standby or go on listening.
    set(0x82, 4, any),
    set(0x94, 7, any),
    // SetRxTxFallbackMode: where the chip goes after a packet. Standby only, though no other choice sends either.
    set(0x93, 2, |b| b[1] == 0x20),
    // SetRfFrequency, SetModulationParams, SetPacketParams: what is listened to. They start nothing.
    set(0x86, 5, any),
    set(0x8B, 5, any),
    set(0x8C, 7, any),
    // SetPacketType: LoRa only. SetBufferBaseAddress: where a packet lies in the chip's memory.
    set(0x8A, 2, |b| b[1] == 1),
    set(0x8F, 3, any),
    // Calibrate and CalibrateImage: the chip measures its own oscillators, converter and mixer in standby. The amplifier
    // has no part in it (data sheet 9.2), and without them the receiver is deaf.
    set(0x89, 2, any),
    set(0x98, 3, any),
    // WriteRegister, one of [`REGISTERS`]. Its length is checked there.
    Rule { op: 0x0D, writes: 0, reads: (0, 0), fits: register },
];

/// How the board is wired. Apart from the others only because each has a limit of its own.
const WIRING: [Rule; 3] = [
    // SetRegulatorMode: which of two regulators feeds the chip.
    set(0x96, 2, |b| b[1] <= 1),
    // SetDIO3AsTcxoCtrl: the supply of the oscillator, not above what the maker of the board uses (2.4 V).
    set(0x97, 5, |b| b[1] <= 4),
    // SetDIO2AsRfSwitchCtrl: on. DIO2 is high while the chip sends and low at all other times, so the antenna stays with
    // the receiver.
    set(0x9D, 2, |b| b[1] == 1),
];

/// Where a receiver may write, and how many bytes: a longer write would go on into the registers behind.
/// Not among them: 0x08E7 (limit of the amplifier's current), 0x08D8 (its protection), 0x0889 (modulation while
/// sending), and 0x0736 (IQ polarity), whose value after a reset is right for listening.
const REGISTERS: [(u16, usize); 5] = [
    // LoRa sync word.
    (0x0740, 2),
    // Gain of the receiver.
    (0x08AC, 1),
    // Which registers outlive the sleep of the duty cycle: only the gain, see `register`.
    (0x029F, 3),
    // Erratum 15.3: stopping the timer of the last reception.
    (0x0902, 1),
    (0x0944, 1),
];

const RETENTION: u16 = 0x029F;

fn register(b: &[u8]) -> bool {
    let Some(([_, high, low], data)) = b.split_first_chunk() else { return false };
    let at = u16::from_be_bytes([*high, *low]);
    REGISTERS.contains(&(at, data.len())) && (at != RETENTION || data == [0x01, 0x08, 0xAC])
}

/// One bit for each command, set if there is a rule for it. It is asked first, and lies in the firmware under this
/// name: `tools/check_radio.py` reads it there and knows by itself which bits must be clear.
#[used]
pub static ALLOWED: [u8; 32] = {
    let mut bits = [0; 32];
    let mut i = 0;
    while i < RULES.len() {
        bits[RULES[i].op as usize / 8] |= 1 << (RULES[i].op % 8);
        i += 1;
    }
    i = 0;
    while i < WIRING.len() {
        bits[WIRING[i].op as usize / 8] |= 1 << (WIRING[i].op % 8);
        i += 1;
    }
    bits
};

/// More than any rule needs to see: the longest command has 9 bytes.
const HEAD: usize = 12;

/// Whether a transfer that begins with these bytes, has so many in all and then reads so many may go out.
fn may_pass(head: &[u8], written: usize, read: usize) -> bool {
    let Some(op) = head.first() else { return false };
    // No rule is longer than the head, so whoever wrote more is refused here.
    if head.len() != written || ALLOWED[usize::from(op / 8)] & 1 << (op % 8) == 0 {
        return false;
    }
    RULES.iter().chain(&WIRING).any(|r| {
        r.op == *op
            && (r.writes == 0 || r.writes == written)
            && (r.reads.0..=r.reads.1).contains(&read)
            && (r.fits)(head)
    })
}

/// The bus of a radio that only listens.
pub struct ListenOnly<SPI> {
    spi: SPI,
    refused: u32,
    last: u8,
}

impl<SPI> ListenOnly<SPI> {
    pub const fn new(spi: SPI) -> Self {
        Self { spi, refused: 0, last: 0 }
    }

    /// How many transfers were refused, and the command of the last one.
    pub fn refused(&self) -> (u32, u8) {
        (self.refused, self.last)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockError<E> {
    /// This is nothing for a receiver. The chip was not selected.
    Refused(u8),
    Bus(E),
}

impl<E: SpiError> SpiError for LockError<E> {
    fn kind(&self) -> ErrorKind {
        match self {
            Self::Refused(_) => ErrorKind::Other,
            Self::Bus(e) => e.kind(),
        }
    }
}

impl<SPI: ErrorType> ErrorType for ListenOnly<SPI> {
    type Error = LockError<SPI::Error>;
}

impl<SPI: SpiDevice> SpiDevice for ListenOnly<SPI> {
    async fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), Self::Error> {
        let (mut head, mut written, mut read, mut plain) = ([0; HEAD], 0usize, 0usize, true);
        for o in operations.iter() {
            match o {
                // All that is written comes before all that is read.
                Operation::Write(bytes) if read == 0 => {
                    head.iter_mut().skip(written).zip(*bytes).for_each(|(h, b)| *h = *b);
                    written = written.saturating_add(bytes.len());
                }
                Operation::Read(bytes) => read = read.saturating_add(bytes.len()),
                // What is written while reading is a command, too.
                _ => plain = false,
            }
        }
        if !plain || !may_pass(&head[..written.min(HEAD)], written, read) {
            (self.refused, self.last) = (self.refused.saturating_add(1), head[0]);
            return Err(LockError::Refused(head[0]));
        }
        self.spi.transaction(operations).await.map_err(LockError::Bus)
    }
}
