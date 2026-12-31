//! What a hostile radio may say, for the test beside this and for the target
//! `bluetooth` of `cargo xtask soak`. It stands where the controller does, so
//! that also a fault of that ends nothing here.

use bt_hci_transport::{PacketKind, PacketToController, PacketToHost, ReadHciError, Transport};
use embassy_futures::block_on;
use embassy_futures::select::select3;
use embedded_io::{Read, ReadExactError};
use hand_blue::Bond;
use hand_blue::advert::Advert;
use hand_blue::bond::clean;
use hand_blue::guard::{Guard, INPUTS, Radio};
use std::cell::{Cell, RefCell};
use std::convert::Infallible;

#[derive(Debug)]
pub struct Over;

impl core::fmt::Display for Over {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("it has nothing more to say")
    }
}

impl std::error::Error for Over {}

impl embedded_io::Error for Over {
    fn kind(&self) -> embedded_io::ErrorKind {
        embedded_io::ErrorKind::Other
    }
}

impl From<ReadHciError<Infallible>> for Over {
    fn from(_: ReadHciError<Infallible>) -> Self {
        Self
    }
}

/// Says one packet after the other, and hears nothing.
struct Script<'a>(RefCell<&'a [u8]>, &'a Cell<usize>);

impl embedded_io::ErrorType for Script<'_> {
    type Error = Over;
}

impl Transport for Script<'_> {
    async fn read<'a, P: PacketToHost<'a>>(&self, rx: &'a mut [u8]) -> Result<P, Over> {
        // Whoever waits for something has a turn first.
        embassy_futures::yield_now().await;
        let mut left = self.0.borrow_mut();
        let (kind, rest) = left.split_first().ok_or(Over)?;
        *left = rest;
        let kind = if kind % 2 == 0 { PacketKind::AclData } else { PacketKind::Event };
        P::read_hci(kind, &mut *left, rx).map_err(|_| Over)
    }

    async fn write<P: PacketToController>(&self, tx: &P) -> Result<(), Over> {
        let mut out = vec![0; tx.size()];
        tx.write_hci(&mut out[..]).map_err(|_| Over)?;
        // Ours: one short message of the attribute protocol, and whole.
        assert!(matches!(P::KIND, PacketKind::AclData));
        assert!((9..=31).contains(&out.len()) && out[6..8] == [4, 0], "{out:x?}");
        assert_eq!(usize::from(out[4]) + 8, out.len());
        self.1.set(self.1.get() + 1);
        Ok(())
    }
}

/// What the host stack gets.
struct Got(PacketKind, Vec<u8>);

impl<'d> PacketToHost<'d> for Got {
    fn read_hci<R: Read>(kind: PacketKind, data: &mut R, _: &'d mut [u8]) -> Result<Self, ReadHciError<R::Error>> {
        let mut all = Vec::new();
        let mut one = [0];
        loop {
            match data.read_exact(&mut one) {
                Ok(()) => all.push(one[0]),
                Err(ReadExactError::UnexpectedEof) => return Ok(Self(kind, all)),
                Err(ReadExactError::Other(e)) => return Err(ReadHciError::Read(ReadExactError::Other(e))),
            }
        }
    }

    async fn read_hci_async<R: embedded_io_async::Read>(
        _: PacketKind,
        _: &mut R,
        _: &'d mut [u8],
    ) -> Result<Self, ReadHciError<R::Error>> {
        unreachable!("the guard hands over a slice")
    }
}

/// Everything the host stack may hear, by the length that it must have.
fn is_sound(p: &Got, pairing: bool) -> bool {
    match (&p.0, &p.1[..]) {
        (PacketKind::Event, [0x3e, len, sub, rest @ ..]) => {
            usize::from(*len) == rest.len() + 1
                && matches!((sub, len), (1, 19) | (3, 10) | (7, 11) | (10, 31) | (12, 6))
        }
        (PacketKind::Event, [code, len, rest @ ..]) => {
            usize::from(*len) == rest.len()
                && match code {
                    0x05 | 0x08 => *len == 4,
                    0x30 => *len == 3,
                    0x13 => *len == 5 && rest[0] == 1,
                    0x0e | 0x0f => true,
                    _ => false,
                }
        }
        (PacketKind::AclData, [_, _, a, b, c, d, channel, 0, data @ ..]) => {
            let whole = usize::from(u16::from_le_bytes([*a, *b])) == data.len() + 4;
            let long = usize::from(u16::from_le_bytes([*c, *d])) == data.len();
            whole && long && (*channel == 5 && data.len() == 12 || *channel == 6 && pairing && data.len() >= 2)
        }
        _ => false,
    }
}

/// What came of it all.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Tally {
    pub to_host: usize,
    pub reports: usize,
    pub answers: usize,
    /// Messages of ours: questions, and answers to those of the keyboard.
    pub said: usize,
}

/// The first byte says whether the owner pairs, and the rest are packets.
pub fn radio(data: &[u8]) -> Tally {
    let Some((how, packets)) = data.split_first() else { return Tally::default() };
    let (to_host, reports, answers, said) = Default::default();
    let tally: (Cell<usize>, Cell<usize>, Cell<usize>, Cell<usize>) = (to_host, reports, answers, said);
    let more = |c: &Cell<usize>| c.set(c.get() + 1);
    let pairing = how % 2 == 1;
    let mut left = packets;
    while let Some((_, rest)) = Advert::read(left) {
        assert!(rest.len() < left.len(), "it goes on");
        left = rest;
    }
    if let Some(b) = Bond::open(clean(packets), packets.get(..40).unwrap_or_default()) {
        assert!(Bond::open(b.name, &b.secret()) == Some(b));
    }
    let guard = Guard::new(Script(RefCell::new(packets), &tally.3));
    let host = async {
        loop {
            let Ok(p) = Radio(&guard).read::<Got>(&mut []).await else { return };
            assert!(is_sound(&p, pairing), "{:x?}", p.1);
            more(&tally.0);
            let mut places = [0; INPUTS];
            places[0] = 0x0010;
            if how & 2 != 0 {
                guard.open(places);
            } else {
                guard.open_too(0x0010);
            }
        }
    };
    let owner = async {
        loop {
            guard.allow_pairing(pairing);
            // One question after the other, whatever comes back.
            match guard.ask(&[0x0a, 1, 0], |a| assert!(!a.is_empty() && matches!(a[0], 1 | 0x0b))).await {
                Ok(()) => more(&tally.2),
                Err(_) => guard.linked().await,
            }
        }
    };
    let keys = async {
        loop {
            let r = guard.report().await;
            assert_eq!(r.handle, 0x0010, "from a place that is open");
            more(&tally.1);
        }
    };
    block_on(select3(host, select3(guard.serve(), owner, keys), std::future::pending::<()>()));
    Tally { to_host: tally.0.get(), reports: tally.1.get(), answers: tally.2.get(), said: tally.3.get() }
}

/// A connection, encryption, and what a keyboard says then.
pub fn samples() -> Vec<Vec<u8>> {
    let begin: &[u8] = &[1, 0x3e, 19, 1, 0, 1, 0, 0, 1, 2, 0, 0, 0, 0, 0xc0, 24, 0, 0, 0, 200, 0, 0];
    let secure: &[u8] = &[1, 0x08, 4, 0, 1, 0, 1];
    let end: &[u8] = &[1, 0x05, 4, 0, 1, 0, 0x13];
    let sent: &[u8] = &[1, 0x13, 5, 1, 1, 0, 2, 0];
    let say = |channel: u8, data: &[u8]| {
        let n = data.len() as u8;
        [&[2, 1, 0x20, n + 4, 0, n, 0, channel, 0], data].concat()
    };
    let key = say(4, &[0x1b, 0x10, 0, 0, 0, 4, 0, 0, 0, 0, 0]);
    let advert: &[u8] = &[1, 0x3e, 21, 2, 1, 0, 1, 2, 0, 0, 0, 0, 0xc0, 9, 2, 1, 6, 5, 9, b'K', b'e', b'y', b's', 0xc4];
    vec![
        [&[0], advert, begin, secure, sent, &key, &say(4, &[0x0b, 1, 2]), &key, end].concat(),
        [&[3], begin, &say(6, &[2, 0, 0, 0x0d, 16, 0, 1]), &say(6, &[5, 3]), secure, &key, end, begin].concat(),
        [&[2], begin, &say(4, &[]), &say(4, &[2, 23, 0]), &say(4, &[0x1d, 0x10, 0, 1]), sent, sent].concat(),
        // One message in two pieces.
        [&[2], begin, secure, &[2, 1, 0x20, 6, 0, 5, 0, 4, 0, 0x1b, 0x10], &[2, 1, 0x10, 3, 0, 0, 4, 0], end].concat(),
        [&[1], begin, &say(5, &[0x12, 1, 8, 0, 12, 0, 24, 0, 0, 0, 200, 0]), end].concat(),
    ]
}
