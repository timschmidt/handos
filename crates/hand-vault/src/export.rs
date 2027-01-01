//! One file with the whole vault, sealed under its own passphrase.
//!
//! The form is described in `FORMAT.md`, and `tools/open_export.py` reads it
//! on any computer, so the owner's data never depends on this device. A file
//! is a header and one sealed piece per entry; each piece is bound to the
//! header and to its place, and a closing piece holds the number of entries.
//! So a file that was cut, shuffled, or mixed from two is refused. What a
//! file shows without the passphrase: how many entries, and their sizes in
//! steps of 64 bytes.
//!
//! No input or output here: the caller moves the bytes.

use crate::entry::{Entry, HEAD, MAX_ENTRY};
use crate::kdf::{self, Cost};
use crate::keys::{OVERHEAD, START, Sealer};
use crate::lock::MAX_CODE;
use crate::secret::Secret;
use crate::{Error, Random};
use argon2::Block;
use zeroize::Zeroize;

pub const HEADER: usize = 40;
/// Shortest passphrase for a file, which can be attacked at leisure. Better
/// is one from [`crate::generate::passphrase`].
pub const MIN_PASSPHRASE: usize = 10;
/// Longest piece with its length in front: the buffer that always is enough.
pub const MAX_PIECE: usize = 4 + MAX_ENTRY + OVERHEAD;

const MAGIC: &[u8; 8] = b"HVEXPORT";
const VERSION: u8 = 1;
/// Argon2id, version 1.3.
const KDF: u8 = 1;
const CONTEXT: &[u8] = b"export";
/// Set in the length of the closing piece.
const LAST: u32 = 1 << 31;

/// Writes a file: [`Export::derive`], [`Export::header`], then every entry, then [`Export::finish`].
pub struct Export {
    header: [u8; HEADER],
    pair: Secret<64>,
    ready: bool,
    count: u32,
}

impl Export {
    pub fn new(cost: Cost, random: &mut impl Random) -> Result<Self, Error> {
        let mut header = [0; HEADER];
        header[..8].copy_from_slice(MAGIC);
        header[8..12].copy_from_slice(&[VERSION, KDF, 0, 0]);
        header[12..16].copy_from_slice(&cost.kib.to_le_bytes());
        header[16..20].copy_from_slice(&cost.passes.to_le_bytes());
        header[20..24].copy_from_slice(&1u32.to_le_bytes());
        random.fill(&mut header[24..])?;
        Ok(Export { header, pair: Secret::new(), ready: false, count: 0 })
    }

    /// The slow part. `memory` as in [`crate::lock::Attempt::derive`].
    pub fn derive(&mut self, passphrase: &[u8], memory: &mut [Block]) -> Result<(), Error> {
        if !(MIN_PASSPHRASE..=MAX_CODE).contains(&passphrase.len()) {
            return Err(Error::Length);
        }
        derive(&self.header, passphrase, memory, &mut self.pair)?;
        self.ready = true;
        Ok(())
    }

    pub fn header(&self) -> &[u8; HEADER] {
        &self.header
    }

    fn piece<'o>(
        &self,
        plain: &[u8],
        last: u32,
        out: &'o mut [u8],
        random: &mut impl Random,
    ) -> Result<&'o [u8], Error> {
        if !self.ready {
            return Err(Error::Locked);
        }
        let len = (plain.len() + OVERHEAD) as u32 | last;
        let (front, rest) = out.split_first_chunk_mut::<4>().ok_or(Error::NoSpace)?;
        *front = len.to_le_bytes();
        let context = [CONTEXT, &self.header[..], &self.count.to_le_bytes(), &len.to_le_bytes()];
        Sealer::from_pair(&self.pair).seal(&context, plain, rest, random)?;
        out.get(..4 + plain.len() + OVERHEAD).ok_or(Error::NoSpace)
    }

    /// The next piece of the file, at most [`MAX_PIECE`] long.
    pub fn entry<'o>(&mut self, e: &Entry, out: &'o mut [u8], random: &mut impl Random) -> Result<&'o [u8], Error> {
        let done = self.piece(e.plain()?, 0, out, random)?;
        self.count += 1;
        Ok(done)
    }

    /// The closing piece: 49 bytes.
    pub fn finish<'o>(&self, out: &'o mut [u8], random: &mut impl Random) -> Result<&'o [u8], Error> {
        self.piece(&self.count.to_le_bytes(), LAST, out, random)
    }
}

fn derive(header: &[u8; HEADER], phrase: &[u8], memory: &mut [Block], pair: &mut Secret<64>) -> Result<(), Error> {
    let word = |i: usize| u32::from_le_bytes([header[i], header[i + 1], header[i + 2], header[i + 3]]);
    let cost = Cost { kib: word(12), passes: word(16) };
    kdf::derive(phrase, header.last_chunk().ok_or(Error::Malformed)?, &[], cost, memory, pair)
}

/// What comes next in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    len: u32,
}

impl Piece {
    /// Bytes to read before [`Import::open`].
    pub fn size(&self) -> usize {
        (self.len & !LAST) as usize
    }
}

/// Reads a file: header, [`Import::derive`], then pieces until `open` gives `None`.
pub struct Import {
    header: [u8; HEADER],
    cost: Cost,
    pair: Secret<64>,
    ready: bool,
    count: u32,
    done: bool,
}

impl Import {
    pub fn new(header: &[u8; HEADER]) -> Result<Self, Error> {
        let word = |i: usize| u32::from_le_bytes([header[i], header[i + 1], header[i + 2], header[i + 3]]);
        let cost = Cost { kib: word(12), passes: word(16) };
        if &header[..8] != MAGIC || header[8..12] != [VERSION, KDF, 0, 0] || word(20) != 1 || !cost.is_sane() {
            return Err(Error::Malformed);
        }
        Ok(Import { header: *header, cost, pair: Secret::new(), ready: false, count: 0, done: false })
    }

    /// How much memory the file asks for, and how long it will take.
    pub fn cost(&self) -> Cost {
        self.cost
    }

    /// From the first piece on again, with the same passphrase: whoever reads a
    /// file to its end before believing any of it reads it twice.
    pub fn again(&mut self) {
        (self.count, self.done) = (0, false);
    }

    /// Nothing was opened yet. [`Error::Refused`] now means the passphrase.
    pub fn is_at_start(&self) -> bool {
        self.count == 0
    }

    pub fn derive(&mut self, passphrase: &[u8], memory: &mut [Block]) -> Result<(), Error> {
        if passphrase.len() > MAX_CODE {
            return Err(Error::Length);
        }
        derive(&self.header, passphrase, memory, &mut self.pair)?;
        self.ready = true;
        Ok(())
    }

    /// From the four bytes in front of a piece.
    pub fn piece(&self, front: [u8; 4]) -> Result<Piece, Error> {
        let p = Piece { len: u32::from_le_bytes(front) };
        let fits = (OVERHEAD + 1..=MAX_PIECE - 4).contains(&p.size());
        if fits && !self.done { Ok(p) } else { Err(Error::Malformed) }
    }

    /// Opens the piece in `buf`, whose first [`Piece::size`] bytes were read
    /// from the file. `None` is the proper end. [`Error::Refused`] at the
    /// first piece nearly always means a wrong passphrase, later damage.
    pub fn open<'b>(&mut self, piece: Piece, buf: &'b mut [u8]) -> Result<Option<Entry<'b>>, Error> {
        if !self.ready {
            return Err(Error::Locked);
        }
        let to = buf.get_mut(..piece.size()).ok_or(Error::NoSpace)?;
        let context = [CONTEXT, &self.header[..], &self.count.to_le_bytes(), &piece.len.to_le_bytes()];
        let n = Sealer::from_pair(&self.pair).open(&context, to)?.len();
        let plain = START..START + n;
        if piece.len & LAST != 0 {
            self.done = true;
            let right = to.get(plain) == Some(&self.count.to_le_bytes());
            return if right { Ok(None) } else { Err(Error::Malformed) };
        }
        self.count += 1;
        to.copy_within(plain, 0);
        if n <= HEAD {
            to.zeroize();
            return Err(Error::Malformed);
        }
        Entry::from_plain(buf, n).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::{Field, Head, Kind, Role};
    use crate::testing::{TestRandom, Xorshift};

    const PHRASE: &[u8] = b"correct horse battery";

    fn samples() -> Vec<(Kind, &'static str, &'static str, Vec<Field<'static>>)> {
        vec![
            (
                Kind::LOGIN,
                "Forge",
                "me@example.org",
                vec![
                    Field::new(Role::USER, "me@example.org"),
                    Field::new(Role::PASSWORD, "päss\"wörd,🔑"),
                    Field::new(Role::URL, "https://forge.example.org/login"),
                    Field::custom("Security question", "None of your business", true),
                ],
            ),
            (Kind::NOTE, "Alarm system", "", vec![Field::new(Role::NOTES, "Line one\nLine two\n")]),
            (
                Kind::SSH_KEY,
                "Attic",
                "root",
                vec![
                    Field { role: Role::SSH_PRIVATE, hidden: true, label: "", value: &[0xff, 0, 1, 2, 3] },
                    Field::new(Role::SSH_PUBLIC, "ssh-ed25519 AAAA"),
                ],
            ),
            (Kind::CARD, "", "", vec![]),
        ]
    }

    /// The whole file, and where its pieces begin.
    fn write() -> (Vec<u8>, Vec<usize>) {
        let mut random = TestRandom::new();
        let mut x = Export::new(Cost { kib: 64, passes: 1 }, &mut random).unwrap();
        x.derive(PHRASE, &mut [Block::new(); 64]).unwrap();
        let mut file = x.header().to_vec();
        let mut starts = vec![];
        let (mut buf, mut out) = (vec![0; 1000], vec![0; 1000]);
        for (kind, title, subtitle, fields) in samples() {
            let mut e = Entry::new(&mut buf, &Head::new(kind, title, subtitle)).unwrap();
            fields.iter().for_each(|f| e.push(f).unwrap());
            starts.push(file.len());
            file.extend(x.entry(&e, &mut out, &mut random).unwrap());
        }
        let e = Entry::from_otp(&mut buf, "otpauth://totp/Mail:me?secret=JBSWY3DPEHPK3PXP").unwrap();
        starts.push(file.len());
        file.extend(x.entry(&e, &mut out, &mut random).unwrap());
        starts.push(file.len());
        file.extend(x.finish(&mut out, &mut random).unwrap());
        (file, starts)
    }

    /// One line per entry and field, as `tests/data/make.py` writes them.
    fn read(file: &[u8], phrase: &[u8]) -> Result<Vec<String>, Error> {
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let (header, mut rest) = file.split_first_chunk().ok_or(Error::Malformed)?;
        let mut i = Import::new(header)?;
        i.derive(phrase, &mut [Block::new(); 256])?;
        let mut lines = vec![];
        let mut buf = vec![0; MAX_PIECE];
        loop {
            let (front, after) = rest.split_first_chunk().ok_or(Error::Malformed)?;
            let piece = i.piece(*front)?;
            let (b, after) = after.split_at_checked(piece.size()).ok_or(Error::Malformed)?;
            buf[..b.len()].copy_from_slice(b);
            rest = after;
            let Some(e) = i.open(piece, &mut buf)? else { break };
            let h = e.head()?;
            let (t, s) = (hex(h.title.as_bytes()), hex(h.subtitle.as_bytes()));
            lines.push(format!("entry {} {} -{t} -{s}", h.kind.0, u8::from(h.favourite)));
            for f in e.fields() {
                let (label, value) = (hex(f.label.as_bytes()), hex(f.value));
                lines.push(format!("field {} {} -{label} -{value}", f.role.0, u8::from(f.hidden)));
            }
        }
        if rest.is_empty() { Ok(lines) } else { Err(Error::Malformed) }
    }

    /// Written with libsodium and the Argon2 reference code.
    #[test]
    fn file_from_python() {
        let file = include_bytes!("../tests/data/export-by-python.bin");
        let lines = read(file, PHRASE).unwrap();
        assert_eq!(lines.join("\n") + "\n", include_str!("../tests/data/export-by-python.txt"));
        assert_eq!(read(file, b"correct horse batterz").err(), Some(Error::Refused));
    }

    /// `make.py check` has opened exactly this file. If the form has to
    /// change: HANDOS_WRITE_SEEDS=1, then run it again.
    #[test]
    fn file_for_python() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/export-by-handos.bin");
        let (file, _) = write();
        if std::env::var_os("HANDOS_WRITE_SEEDS").is_some() {
            std::fs::write(path, &file).unwrap();
        }
        assert!(std::fs::read(path).unwrap() == file, "differs from the file that Python has opened");
        assert_eq!(read(&file, PHRASE).unwrap().iter().filter(|l| l.starts_with("entry")).count(), 5);
    }

    #[test]
    fn damage() {
        let (file, starts) = write();
        assert!(read(&file, PHRASE).is_ok());
        let mut x = Xorshift(6);
        for i in 0..file.len() {
            // The cost is not tried with large values here; see below.
            if (12..20).contains(&i) {
                continue;
            }
            let mut f = file.clone();
            f[i] ^= 1 << x.below(8);
            assert!(read(&f, PHRASE).is_err(), "{i}");
        }
        for n in 0..file.len() {
            assert!(read(&file[..n], PHRASE).is_err());
        }
        assert!(read(&[&file[..], b"x"].concat(), PHRASE).is_err());
        // Pieces left out, twice, in another order.
        let ends = [&starts[1..], &[file.len()]].concat();
        let pieces: Vec<&[u8]> = starts.iter().zip(ends).map(|(a, b)| &file[*a..b]).collect();
        for order in [&[0, 1, 2, 3, 5][..], &[0, 0, 1, 2, 3, 4, 5], &[1, 0, 2, 3, 4, 5], &[5], &[0, 5]] {
            let f = order.iter().fold(file[..HEADER].to_vec(), |f, i| [&f, pieces[*i]].concat());
            assert!(read(&f, PHRASE).is_err(), "{order:?}");
        }
    }

    #[test]
    fn twice() {
        let (file, starts) = write();
        let mut i = Import::new(file.first_chunk().unwrap()).unwrap();
        i.derive(PHRASE, &mut [Block::new(); 64]).unwrap();
        let mut buf = vec![0; MAX_PIECE];
        for _ in 0..2 {
            assert!(i.is_at_start());
            for (n, at) in starts.iter().enumerate() {
                let piece = i.piece(*file[*at..].first_chunk().unwrap()).unwrap();
                buf[..piece.size()].copy_from_slice(&file[at + 4..][..piece.size()]);
                assert_eq!(i.open(piece, &mut buf).unwrap().is_none(), n == starts.len() - 1);
                assert!(!i.is_at_start());
            }
            i.again();
        }
    }

    #[test]
    fn senseless_headers() {
        let (file, _) = write();
        let mut x = Xorshift(9);
        for _ in 0..10_000 {
            let mut h: [u8; HEADER] = *file.first_chunk().unwrap();
            for _ in 0..1 + x.below(3) {
                h[8 + x.below(16)] = x.next() as u8;
            }
            if let Ok(i) = Import::new(&h) {
                assert!(i.cost().is_sane());
                for front in [[0; 4], [0xff; 4], [41, 0, 0, 0], (x.next() as u32).to_le_bytes()] {
                    assert!(i.piece(front).is_err() || i.piece(front).unwrap().size() <= MAX_PIECE - 4);
                }
            }
        }
        let mut i = Import::new(file.first_chunk().unwrap()).unwrap();
        let p = i.piece([42, 0, 0, 0]).unwrap();
        assert_eq!(i.open(p, &mut [0; 100]).err(), Some(Error::Locked), "not derived");
    }

    #[test]
    fn no_file_without_a_good_passphrase() {
        let mut x = Export::new(Cost { kib: 8, passes: 1 }, &mut TestRandom::new()).unwrap();
        assert_eq!(x.finish(&mut [0; 100], &mut TestRandom::new()).err(), Some(Error::Locked));
        assert_eq!(x.derive(b"123456789", &mut [Block::new(); 8]), Err(Error::Length));
        assert_eq!(x.finish(&mut [0; 100], &mut TestRandom::new()).err(), Some(Error::Locked));
    }
}
