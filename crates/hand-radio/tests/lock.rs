//! What the lock of a receiver lets through, against a chip that writes down whatever reaches it.

use embedded_hal_async::spi::{ErrorKind, ErrorType, Operation, SpiDevice};
use hand_radio::lock::{ALLOWED, ListenOnly, LockError};
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

/// Commands that send, or that serve nothing else: transmit, both test modes, activity detection and its settings, the
/// packet to send, power, and the amplifier.
const SENDING: [u8; 8] = [0x83, 0xD1, 0xD2, 0xC5, 0x88, 0x0E, 0x8E, 0x95];

#[derive(Default)]
struct Wire(Vec<Vec<u8>>);
impl ErrorType for Wire {
    type Error = ErrorKind;
}
impl SpiDevice for Wire {
    async fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), ErrorKind> {
        let mut all = vec![];
        for o in operations {
            match o {
                Operation::Write(b) => all.extend_from_slice(b),
                Operation::Read(b) => b.fill(0),
                _ => panic!("neither written nor read"),
            }
        }
        self.0.push(all);
        Ok(())
    }
}
/// What came back, what reached the chip, and how many were refused with the last of them.
type Tried = (Result<(), LockError<ErrorKind>>, Vec<Vec<u8>>, (u32, u8));

/// The lock over a wire that is looked at from outside.
fn try_out(operations: &mut [Operation<'_, u8>]) -> Tried {
    struct Lent<'a>(&'a mut Wire);
    impl ErrorType for Lent<'_> {
        type Error = ErrorKind;
    }
    impl SpiDevice for Lent<'_> {
        async fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), ErrorKind> {
            self.0.transaction(operations).await
        }
    }
    let mut wire = Wire::default();
    let mut lock = ListenOnly::new(Lent(&mut wire));
    let result = now(lock.transaction(operations));
    let refused = lock.refused();
    (result, wire.0, refused)
}

fn now<T>(f: impl Future<Output = T>) -> T {
    match pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(t) => t,
        Poll::Pending => panic!("nothing here waits"),
    }
}

fn passes(bytes: &[u8], read: usize) -> bool {
    let mut answer = vec![0; read];
    let mut whole = [Operation::Write(bytes), Operation::Read(&mut answer)];
    let n = if read == 0 { 1 } else { 2 };
    let (result, wire, refused) = try_out(&mut whole[..n]);
    match result {
        Ok(()) => assert_eq!((wire, refused.0), (vec![bytes.to_vec()], 0)),
        Err(e) => {
            assert_eq!(e, LockError::Refused(bytes.first().copied().unwrap_or(0)));
            assert!(wire.is_empty(), "refused, and yet the chip saw it");
            assert_eq!(refused, (1, bytes.first().copied().unwrap_or(0)));
        }
    }
    result.is_ok()
}

/// Every command with every length and every value in the byte behind it.
#[test]
fn nothing_that_sends_passes_in_any_form() {
    let mut passed = [false; 256];
    for op in 0..=255u8 {
        for len in 1..=20 {
            for second in 0..=255u8 {
                for fill in [0, 1, 0x20, 0xFF] {
                    let mut bytes = vec![fill; len];
                    bytes[0] = op;
                    if let Some(b) = bytes.get_mut(1) {
                        *b = second;
                    }
                    for read in [0, 1, 2, 3] {
                        passed[usize::from(op)] |= passes(&bytes, read);
                    }
                }
            }
        }
        let bit = ALLOWED[usize::from(op / 8)] >> (op % 8) & 1 == 1;
        // The one register command needs a certain address, which is tried below.
        assert!(passed[usize::from(op)] == bit || op == 0x0D, "{op:#04x}: the table for the tool says {bit}");
    }
    for op in SENDING {
        assert!(!passed[usize::from(op)], "{op:#04x}");
        assert_eq!(ALLOWED[usize::from(op / 8)] >> (op % 8) & 1, 0, "{op:#04x}");
    }
    // Sleep, frequency synthesis and the rest that the driver does not use.
    assert_eq!(ALLOWED.iter().map(|b| b.count_ones()).sum::<u32>(), 26);
}

#[test]
fn a_command_must_be_whole_and_alone() {
    let whole: [(&[u8], usize); 5] = [
        (&[0x82, 0xFF, 0xFF, 0xFF], 0),
        (&[0x80, 0x00], 0),
        (&[0x86, 1, 2, 3, 4], 0),
        (&[0x0D, 0x07, 0x40, 0x14, 0x24], 0),
        (&[0x15, 0], 1),
    ];
    for (bytes, read) in whole {
        assert!(passes(bytes, read));
        for n in 0..bytes.len() {
            assert!(!passes(&bytes[..n], read), "{bytes:02x?} cut off after {n}");
        }
        // SetTx for ever behind it, in the same transfer.
        let joined = [bytes, &[0x83, 0, 0, 0]].concat();
        assert!(!passes(&joined, read), "{joined:02x?}");
        assert!(!passes(&[bytes, &[0]].concat(), read));
        assert!(!passes(bytes, read + 1));
        // The same in pieces, as the driver writes registers, or with the piece behind an empty one or an answer.
        let (a, b) = bytes.split_at(1);
        assert!(try_out(&mut [Operation::Write(a), Operation::Write(b)]).0.is_ok() == (read == 0));
        for mut more in [
            vec![Operation::Write(bytes), Operation::Write(&[0x83, 0, 0, 0])],
            vec![Operation::Write(&[]), Operation::Write(&[0x83]), Operation::Write(bytes)],
            vec![Operation::Write(bytes), Operation::Read(&mut [0; 1]), Operation::Write(&[0x83, 0, 0, 0])],
        ] {
            let (result, wire, _) = try_out(&mut more);
            assert!(result.is_err() && wire.is_empty(), "{bytes:02x?}");
        }
    }
    // Longer than all that the lock keeps.
    assert!(!passes(&[0x80; 300], 0) && !passes(&[&[0x80, 0][..], &[0; 298]].concat(), 0));
    // What is written while reading is a command, too.
    for mut o in [Operation::TransferInPlace(&mut [0x80, 0]), Operation::Transfer(&mut [0; 2], &[0x80, 0])] {
        assert!(try_out(core::slice::from_mut(&mut o)).0.is_err());
    }
}

#[test]
fn arguments_that_matter_are_looked_at() {
    // After a packet: standby on the chip's own oscillator, nothing else.
    for mode in 0..=255u8 {
        assert_eq!(passes(&[0x93, mode], 0), mode == 0x20, "{mode:#04x}");
        assert_eq!(passes(&[0x80, mode], 0), mode == 0);
        assert_eq!(passes(&[0x9D, mode], 0), mode == 1);
        assert_eq!(passes(&[0x8A, mode], 0), mode == 1);
        assert_eq!(passes(&[0x97, mode, 0, 1, 0x40], 0), mode <= 4);
    }
    assert!(passes(&[0x08, 1, 0xF7, 0, 0x83, 0, 0, 0, 0], 0));
    for i in 5..9 {
        let mut all = [0x08, 1, 0xF7, 0, 0x83, 0, 0, 0, 0];
        all[i] = 1;
        assert!(!passes(&all, 0), "an event on DIO2 or DIO3");
    }
}

#[test]
fn few_registers_can_be_written_and_all_be_read() {
    let mut open = vec![];
    for at in 0..=0xFFFFu16 {
        let [high, low] = at.to_be_bytes();
        for len in 1..=9 {
            let mut bytes = vec![0x0D, high, low];
            bytes.extend([1, 0x08, 0xAC, 0, 0, 0, 0, 0, 0].iter().take(len));
            if passes(&bytes, 0) {
                open.push((at, len));
            }
        }
    }
    assert_eq!(open, [(0x029F, 3), (0x0740, 2), (0x08AC, 1), (0x0902, 1), (0x0944, 1)]);
    // The list of what outlives sleep holds the gain, and cannot be given another register.
    assert!(!passes(&[0x0D, 0x02, 0x9F, 1, 0x08, 0xE7], 0));
    // Amplifier: its protection, its current, the modulation it is given. And the IQ polarity.
    for at in [0x08D8u16, 0x08E7, 0x0889, 0x0736] {
        let [high, low] = at.to_be_bytes();
        assert!(!passes(&[0x0D, high, low, 0], 0));
        assert!(passes(&[0x1D, high, low, 0], 1));
    }
}
