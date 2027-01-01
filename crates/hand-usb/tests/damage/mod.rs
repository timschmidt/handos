//! A computer that does anything. Shared with `hand-soak`.

use embassy_futures::join::join;
use hand_fs::{BlockDevice, Sector};
use hand_usb::fake::{Computer, Trouble, cable, rest};
use hand_usb::scsi::Unit;
use hand_usb::watch::Limits;
use hand_usb::{End, Identity, Look, Outside, Progress, lend};
use std::cell::Cell;

const SECTORS: u32 = 64;
const ID: Identity<'_> = Identity { vendor: 1, product: 1, maker: "M", name: "N", serial: "0123456789AB" };

/// A card that nobody may use beyond its end, or write if it is locked.
struct Strict<'a> {
    data: Vec<Sector>,
    unit: Unit,
    writes: &'a Cell<u32>,
}

impl Strict<'_> {
    fn range(&self, lba: u32, n: usize) -> std::ops::Range<usize> {
        assert!(self.unit.present && n > 0 && lba as usize + n <= self.data.len(), "{lba} {n}");
        lba as usize..lba as usize + n
    }
}

impl BlockDevice for Strict<'_> {
    type Error = ();
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), ()> {
        let r = self.range(lba, buf.len());
        buf.copy_from_slice(&self.data[r]);
        rest(lba % 3).await;
        if lba == 13 { Err(()) } else { Ok(()) }
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), ()> {
        assert!(!self.unit.read_only);
        let r = self.range(lba, buf.len());
        self.data[r].copy_from_slice(buf);
        self.writes.set(self.writes.get() + 1);
        rest(lba % 3).await;
        if lba == 17 { Err(()) } else { Ok(()) }
    }
    fn sector_count(&self) -> u32 {
        SECTORS
    }
}

struct Hand<'a>(u64, &'a Cell<bool>);

impl Outside for Hand<'_> {
    async fn look(&mut self, _: &Progress) -> Look {
        rest(10).await;
        // Time goes by only when the computer has done all.
        self.0 += if self.1.get() { 250 } else { 0 };
        Look { now: self.0, has_power: true, end: self.1.get().then_some(End::Asked) }
    }
}

/// Plays `data` as what a computer does. Afterwards a good one must find the
/// drive in order.
pub fn hostile(data: &[u8]) {
    let (&first, script) = data.split_first().unwrap_or((&0, &[]));
    let unit = Unit { present: first & 1 == 0, ..Unit::new(SECTORS, first & 2 != 0) };
    let (writes, over) = (Cell::new(0), Cell::new(false));
    let card = Strict { data: vec![[7; 512]; SECTORS as usize], unit, writes: &writes };
    let (controller, mut computer) = cable();
    computer.patience = 400;
    let mut buf = [[0; 512]; 8];
    // From two sectors on.
    let size = 2 + usize::from(first >> 2) % 7;
    let work = async {
        rest(2).await;
        play(&mut computer, script).await;
        // All that a good computer does after trouble.
        let found = async {
            computer.patience = 50_000;
            computer.sleep(false);
            computer.attach().await?;
            computer.ask(&[0x12, 0, 0, 0, 36, 0], 36).await
        };
        let (who, a) = found.await.expect("the drive hangs");
        assert_eq!((who.len(), a.status, a.missing), (36, 0, 0));
        over.set(true);
    };
    let mut hand = Hand(0, &over);
    embassy_futures::block_on(join(
        lend(controller, card, unit, &ID, Limits::USUAL, &mut buf[..size], &mut hand),
        work,
    ));
}

/// One thing after another, each of a byte that says what, and those behind it.
async fn play(c: &mut Computer, mut script: &[u8]) {
    let mut take = |n: usize| {
        let (a, b) = script.split_at_checked(n)?;
        script = b;
        Some(a)
    };
    let _ = c.attach().await;
    while let Some(&[what]) = take(1) {
        let done: Result<(), Trouble> = match what % 12 {
            // A command that is in order, with a block that may not be.
            k @ 0..=3 => {
                let Some(b) = take(12) else { return };
                let len = u32::from(b[11]) * [1, 512, 64, 31][usize::from(k)];
                if b[10] & 1 == 0 {
                    c.ask(&b[..10], len).await.map(|(d, a)| assert!(d.len() as u32 <= len && a.missing <= len))
                } else {
                    c.give(&b[..10], &vec![what; len as usize]).await.map(|a| assert!(a.missing <= len))
                }
            }
            // Half of one: the data never comes, or is never taken.
            4 | 5 => {
                let Some(b) = take(12) else { return };
                let w = c.wrap(&b[..10], u32::from(b[11]) * 512, b[10] & 1 == 0);
                c.send(&w).await
            }
            6 => {
                let Some(b) = take(8) else { return };
                let (value, index) = (u16::from_le_bytes([b[2], b[3]]), u16::from_le_bytes([b[4], b[5]]));
                c.control(b[0], b[1], value, index, u16::from_le_bytes([b[6], b[7]])).await.map(drop)
            }
            7 => {
                let Some(&[n]) = take(1) else { return };
                let Some(b) = take(usize::from(n)) else { return };
                c.send(b).await
            }
            8 => {
                let Some(&[n]) = take(1) else { return };
                c.get(n.into()).await.map(drop)
            }
            9 => c.start_anew().await,
            10 => c.attach().await.map(drop),
            _ => {
                c.sleep(what & 0x10 != 0);
                Ok(())
            }
        };
        // Whatever it was, it was answered or the computer has given up.
        assert_ne!(done, Err(Trouble::Gone));
        rest(u32::from(what >> 4)).await;
    }
}

/// Scripts to begin with.
pub fn samples() -> Vec<Vec<u8>> {
    let read = [1, 0x28, 0, 0, 0, 0, 4, 0, 0, 8, 0, 0, 8];
    let write = [1, 0x2A, 0, 0, 0, 0, 4, 0, 0, 8, 0, 1, 8];
    let bad = [1, 0x2A, 0, 0, 0, 0, 15, 0, 0, 8, 0, 1, 8];
    let eject = [0, 0x1B, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0];
    let halt = [6, 2, 3, 0, 0, 0x81, 0, 0, 0];
    let half = [4, 0x2A, 0, 0, 0, 0, 4, 0, 0, 8, 0, 1, 8];
    [
        &[read, write, read].concat()[..],
        &[&bad[..], &read, &halt, &[9], &read].concat(),
        &[&half[..], &[7, 3, 1, 2, 3, 10], &write].concat(),
        &[&write[..], &eject, &read, &[11, 0x1B]].concat(),
    ]
    .into_iter()
    .flat_map(|s| [0u8, 1, 2, 0x18].map(|head| [&[head], s].concat()))
    .collect()
}
