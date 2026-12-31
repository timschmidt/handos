//! Files that a computer puts onto the card: whole or not at all, and nothing
//! else is harmed.

mod disk;

use disk::*;
use embassy_futures::join::join;
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use hand_books::zip::crc32;
use hand_fs::host::{FaultyDisk, SparseDisk};
use hand_fs::{FsKind, OpenMode, Volume};
use hand_system::put::{Cards, Failed, Memory, PIECE, Put};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::poll_fn;
use std::rc::Rc;
use std::task::Poll;

/// Two ways, and how many bytes the first one still carries before it is cut.
#[derive(Clone)]
struct Wire(Rc<RefCell<([VecDeque<u8>; 2], usize)>>, usize);

impl ErrorType for Wire {
    type Error = ErrorKind;
}

impl Read for Wire {
    async fn read(&mut self, to: &mut [u8]) -> Result<usize, ErrorKind> {
        poll_fn(|_| {
            let w = &mut *self.0.borrow_mut();
            let from = &mut w.0[self.1 ^ 1];
            let n = from.len().min(to.len());
            if n == 0 {
                return if w.1 == 0 { Poll::Ready(Err(ErrorKind::ConnectionReset)) } else { Poll::Pending };
            }
            to.iter_mut().zip(from.drain(..n)).for_each(|(t, b)| *t = b);
            Poll::Ready(Ok(n))
        })
        .await
    }
}

impl Write for Wire {
    async fn write(&mut self, bytes: &[u8]) -> Result<usize, ErrorKind> {
        let w = &mut *self.0.borrow_mut();
        let n = if self.1 == 0 { bytes.len().min(w.1) } else { bytes.len() };
        w.0[self.1].extend(&bytes[..n]);
        if self.1 == 0 {
            w.1 -= n;
        }
        if n == 0 || w.1 == 0 { Err(ErrorKind::ConnectionReset) } else { Ok(n) }
    }
    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

/// The card, and how many more steps it is there, once the file has begun.
struct Slot<'a, 'c>(&'a mut Vol<'c>, usize);

impl Cards for Slot<'_, '_> {
    type Device = FaultyDisk<SparseDisk>;
    async fn with<T>(
        &mut self,
        f: impl AsyncFnOnce(&mut Volume<'_, Self::Device>) -> Result<T, Failed>,
    ) -> Result<T, Failed> {
        self.1 = self.1.checked_sub(1).ok_or(Failed::NoCard)?;
        f(self.0).await
    }
}

/// What the computer does wrong.
#[derive(Clone, Copy, Default)]
struct Faults {
    /// Each so many-th piece arrives damaged.
    damage: Option<usize>,
    /// The sum of the whole is another one.
    sum: u32,
    /// It says nothing more after so many pieces, but the line stays.
    stops: Option<usize>,
}

fn message(kind: u8, place: u64, sum: u32, data: &[u8]) -> Vec<u8> {
    let head = [&[0xf5, kind][..], &(data.len() as u16).to_le_bytes(), &place.to_le_bytes(), &sum.to_le_bytes()];
    [&head.concat(), data].concat()
}

/// Returns what the device has said in the end.
async fn computer(mut line: Wire, data: &[u8], faults: Faults) -> Result<u16, ErrorKind> {
    let (mut at, mut n) = (0, 0);
    loop {
        let piece = &data[at..data.len().min(at + PIECE)];
        let mut m = message(b'P', at as u64, crc32(0, piece), piece);
        if piece.is_empty() {
            m = message(b'E', at as u64, crc32(0, data) ^ faults.sum, &[]);
        } else {
            n += 1;
            if faults.damage.is_some_and(|d| n % d == 0) {
                *m.last_mut().unwrap() ^= 0x10;
            }
        }
        if faults.stops.is_some_and(|s| n > s) {
            m.truncate(100);
        }
        line.write_all(&m).await?;
        let mut h = [0; 16];
        line.read_exact(&mut h).await.map_err(|_| ErrorKind::ConnectionReset)?;
        assert_eq!(h[0], 0xf5);
        match h[1] {
            b'X' => return Ok(u16::from_le_bytes([h[2], h[3]])),
            b'K' | b'R' => at = u64::from_le_bytes(h[4..12].try_into().unwrap()) as usize,
            _ => panic!("{h:?}"),
        }
    }
}

struct Done {
    device: Result<(), Failed>,
    computer: Option<Result<u16, ErrorKind>>,
    disk: FaultyDisk<SparseDisk>,
}

fn send(
    disk: &SparseDisk,
    path: &str,
    data: &[u8],
    faults: Faults,
    bytes: usize,
    steps: usize,
    writes: Option<u64>,
) -> Done {
    let ((device, computer), disk) = on(disk, writes, async |v| {
        let mut m = Box::new(Memory::new());
        let mut slot = Slot(v, ALL);
        let put = match Put::begin(&mut slot, path, data.len() as u64, &mut m).await {
            Ok(p) => p,
            Err(e) => return (Err(e), None),
        };
        slot.1 = steps;
        let ways = Rc::new(RefCell::new((Default::default(), bytes)));
        let (theirs, mut ours) = (Wire(ways.clone(), 0), Wire(ways, 1));
        let (d, c) = join(put.run(&mut slot, &mut ours, &mut m), computer(theirs, data, faults)).await;
        (d, Some(c))
    });
    Done { device, computer, disk }
}

const ALL: usize = usize::MAX;

fn data(n: usize) -> Vec<u8> {
    (0..n as u32).map(|i| (i.wrapping_mul(0x9e37_79b1) >> 24) as u8).collect()
}

#[test]
fn files_arrive_whole() {
    for kind in KINDS {
        let mut disk = card(kind);
        let mut there = owners(&state(&disk));
        for (path, n) in
            [("/a.mp3", 1), ("/Music/New/b c.mp3", 0), ("/Music/c", PIECE), ("/Walks/d.gpx", 3 * PIECE + 77)]
        {
            for damage in [None, Some(3)] {
                let path = &format!("{path}{}", damage.is_some());
                let d = send(&disk, path, &data(n), Faults { damage, ..Faults::default() }, ALL, ALL, None);
                assert_eq!((d.device, d.computer), (Ok(()), Some(Ok(0))), "{path}");
                disk = d.disk.inner.freeze();
                there.insert(path.clone(), Some(data(n)));
                there.entry("/Music".into()).or_insert(None);
                there.entry("/Music/New".into()).or_insert(None);
                let now = state(&disk);
                let now_owners: State = owners(&now);
                assert!(
                    there.iter().filter(|(k, _)| !k.starts_with("/Music")).all(|(k, v)| now_owners.get(k) == Some(v))
                );
                assert_eq!(now_owners.get(path), Some(&Some(data(n))));
                assert!(!now.keys().any(|k| k.starts_with("/.handos/put/")), "{now:?}");
            }
        }
        assert_eq!(owners(&state(&disk)), there);
    }
}

#[test]
fn what_cannot_be() {
    let disk = card(KINDS[2]);
    let before = state(&disk);
    for (path, why) in [
        ("/keep.txt", Failed::Exists),
        ("/KEEP.TXT", Failed::Exists),
        ("/Walks", Failed::Exists),
        ("keep", Failed::Path),
        ("", Failed::Path),
        ("/", Failed::Path),
        ("/x/", Failed::Path),
        ("//x", Failed::Path),
        ("/../x", Failed::Path),
        ("/.handos/x", Failed::Path),
        ("/a/.b/x", Failed::Path),
        ("/keep.txt/x", Failed::Path),
        ("/a*b", Failed::Path),
    ] {
        let d = send(&disk, path, b"new", Faults::default(), ALL, ALL, None);
        assert_eq!((d.device, d.computer), (Err(why), None), "{path}");
        assert_eq!(owners(&state(&d.disk.inner)), owners(&before), "{path}");
    }
    let d = send(&disk, "/large", &data(40 << 20), Faults::default(), ALL, ALL, None);
    assert_eq!((d.device, d.computer), (Err(Failed::Full), None));
}

/// The computer is told why, and nothing stays on the card.
#[test]
fn what_goes_wrong() {
    let disk = card(KINDS[2]);
    let (before, new) = (owners(&state(&disk)), data(5 * PIECE));
    for (faults, steps, why) in [
        (Faults { sum: 1, ..Faults::default() }, ALL, Failed::Sum),
        (Faults { damage: Some(1), ..Faults::default() }, ALL, Failed::Line),
        (Faults { stops: Some(2), ..Faults::default() }, ALL, Failed::Line),
        (Faults::default(), 2, Failed::NoCard),
    ] {
        let d = send(&disk, "/new", &new, faults, ALL, steps, None);
        assert_eq!((d.device, d.computer), (Err(why), Some(Ok(why as u16))));
        let s = state(&d.disk.inner);
        assert_eq!(owners(&s), before);
        // Without the card nothing can be deleted.
        assert!(why == Failed::NoCard || !s.keys().any(|k| k.starts_with("/.handos/put/")), "{why:?}");
        // And the next one works, whatever is left.
        let d = send(&d.disk.inner, "/new", &new, Faults::default(), ALL, ALL, None);
        assert_eq!(d.device, Ok(()));
        let s = state(&d.disk.inner);
        assert!(s["/new"] == Some(new.clone()) && !s.keys().any(|k| k.starts_with("/.handos/put/")));
    }
}

/// A card on which somebody else makes `/new` before the step with this number, once it has begun.
struct Shared<'a, 'c>(&'a mut Vol<'c>, usize);

impl Cards for Shared<'_, '_> {
    type Device = FaultyDisk<SparseDisk>;
    async fn with<T>(
        &mut self,
        f: impl AsyncFnOnce(&mut Volume<'_, Self::Device>) -> Result<T, Failed>,
    ) -> Result<T, Failed> {
        self.1 = self.1.wrapping_sub(1);
        if self.1 == 0 {
            let mut other = self.0.open("/new", OpenMode::CreateNew).await?;
            self.0.write(&mut other, b"theirs").await?;
            self.0.close(other).await?;
        }
        f(self.0).await
    }
}

/// The owner may record or copy something while a long file is on its way.
#[test]
fn a_file_that_came_meanwhile_stays() {
    let new = data(2 * PIECE);
    // Two pieces and the end.
    for step in 1..=3 {
        let (said, disk) = on(&card(KINDS[2]), None, async |v| {
            let mut m = Box::new(Memory::new());
            let mut slot = Shared(v, 0);
            let put = Put::begin(&mut slot, "/new", new.len() as u64, &mut m).await.unwrap();
            slot.1 = step;
            let ways = Rc::new(RefCell::new((Default::default(), ALL)));
            let (theirs, mut ours) = (Wire(ways.clone(), 0), Wire(ways, 1));
            join(put.run(&mut slot, &mut ours, &mut m), computer(theirs, &new, Faults::default())).await
        });
        assert_eq!(said, (Err(Failed::Exists), Ok(Failed::Exists as u16)), "{step}");
        let s = state(&disk.inner);
        assert_eq!(s["/new"], Some(b"theirs".to_vec()), "{step}");
        assert!(!s.keys().any(|k| k.starts_with("/.handos/put/")));
    }
}

#[test]
fn a_cut_line_and_a_cut_power_leave_no_half_file() {
    let new = data(2 * PIECE + 500);
    let bytes = new.len() + 4 * 16;
    for kind in KINDS {
        let disk = card(kind);
        let before = owners(&state(&disk));
        for cut in (1..bytes).step_by(97).chain([bytes - 1]) {
            let d = send(&disk, "/new", &new, Faults::default(), cut, ALL, None);
            assert_eq!(d.device, Err(Failed::Line), "{cut}");
            assert_eq!(owners(&state(&d.disk.inner)), before, "{cut}");
        }
        let whole = send(&disk, "/Sub/new", &new, Faults::default(), ALL, ALL, None);
        let (mut with, mut without) = (0, 0);
        for n in 0..whole.disk.writes_done {
            let d = send(&disk, "/Sub/new", &new, Faults::default(), ALL, ALL, Some(n));
            let mut now = owners(&state(&d.disk.inner));
            now.remove("/Sub");
            match now.remove("/Sub/new") {
                Some(there) => {
                    assert!(there.as_ref() == Some(&new), "{kind:?} {n}: a half file");
                    with += 1;
                }
                None => {
                    assert!(d.device.is_err(), "{kind:?} {n}: it is said to be there");
                    without += 1;
                }
            }
            assert_eq!(now, before, "{kind:?} {n}");
        }
        assert!(without > 5 && with + without == whole.disk.writes_done, "{with} {without}");
    }
    assert_eq!(KINDS[2].0, FsKind::ExFat);
}
