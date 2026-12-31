//! Data too big for one packet: sent over a link in parts that the receiver
//! asks for, so losses are repaired and the receiver sets the pace.
//!
//! The whole is encrypted once and then cut up, so both sides hold it in one
//! buffer that the caller provides.

use crate::bunzip;
use crate::crypto::{open_in_place, seal, sha256, short, token_len};
use crate::link::Link;
use crate::msgpack::{Reader, Writer};
use crate::packet::{Kind, PacketBuf, context};
use crate::{Address, Error, Random};

/// Part hashes that fit into one offer or map packet.
pub const MAP_BLOCK: usize = 74;
/// Random bytes in front of the data, inside the encryption.
const SALT: usize = 4;

const ENCRYPTED: u8 = 1;
const COMPRESSED: u8 = 2;
/// One of several segments.
const SEGMENT: u8 = 4;
const REQUEST: u8 = 8;
const RESPONSE: u8 = 16;

type PartHash = [u8; 4];

/// What the data is, so that the receiver can tell without looking inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// Anything the application understands, such as a message.
    Data,
    /// A [`crate::request::Request`], with its id.
    Request(Address),
    /// A [`crate::request::Response`], with the id of the request.
    Response(Address),
}

/// Buffer size for sending or receiving `n` bytes.
pub const fn buffer_len(n: usize) -> usize {
    token_len(n + SALT)
}

/// Data too long for one resource goes as several, one after the other over the
/// same link. Each is complete in itself; the receiver joins them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    /// From 1 to `count`.
    pub number: u32,
    pub count: u32,
    /// The same for all segments that belong together: hash of the first.
    pub whole: [u8; 32],
}

/// A resource on its way out. Borrows its buffer until it is done.
pub struct Outgoing<'b> {
    buf: &'b mut [u8],
    /// Bytes of it that are to go.
    len: usize,
    size: u32,
    purpose: Purpose,
    segment: Segment,
    random: [u8; 4],
    hash: [u8; 32],
    proof: [u8; 32],
    part: usize,
    /// Where the search for the next wanted part starts.
    next: usize,
    /// Parts up to the last one that was ever sent.
    reached: usize,
    /// Packets that may still be sent for it.
    left: usize,
}

/// Every part is sent at most this often on average: enough for a bad line, but
/// a receiver that never has enough does not get all our airtime.
const OFTEN: usize = 8;

fn part_hash(part: &[u8], random: &[u8; 4]) -> PartHash {
    short(&sha256(&[part, random]))
}

impl<'b> Outgoing<'b> {
    /// Encrypts the parts, joined, into `buf`, which needs [`buffer_len`] of their size.
    pub fn new(
        link: &Link,
        parts: &[&[u8]],
        purpose: Purpose,
        buf: &'b mut [u8],
        rng: &mut impl Random,
    ) -> Result<Self, Error> {
        const MOST: usize = 4;
        let random: [u8; 4] = rng.bytes();
        let salt: [u8; SALT] = rng.bytes();
        // Room for the added fields: hashes and encryption take a flat list.
        let mut list: [&[u8]; MOST + 1] = [&[]; MOST + 1];
        list.get_mut(..parts.len()).filter(|_| parts.len() <= MOST).ok_or(Error::Full)?.copy_from_slice(parts);
        list[parts.len()] = &random;
        let hash = sha256(&list);
        list[parts.len()] = &hash;
        let proof = sha256(&list);
        list[parts.len()] = &[];
        list.rotate_right(1);
        list[0] = &salt;
        let len = seal(link.key(), rng, &list, buf)?;
        let size = parts.iter().map(|p| p.len()).sum::<usize>();
        let size = u32::try_from(size).map_err(|_| Error::Full)?;
        let segment = Segment { number: 1, count: 1, whole: hash };
        let part = link.part_size();
        // One more for the map, which goes along with the parts.
        let left = OFTEN * (len.div_ceil(part) + len.div_ceil(part).div_ceil(MAP_BLOCK) + 1);
        Ok(Self { buf, len, size, purpose, segment, random, hash, proof, part, next: 0, reached: 0, left })
    }

    /// Makes it one segment of data of `total` bytes. All but the first need the
    /// [`Self::hash`] of the first. Offer the next one when this one is proven.
    /// Segments may be short, so a long file needs little memory.
    pub fn segment(mut self, number: u32, count: u32, first: Option<&[u8; 32]>, total: u32) -> Self {
        self.segment = Segment { number, count, whole: first.copied().unwrap_or(self.hash) };
        self.size = total;
        self
    }

    pub fn hash(&self) -> &[u8; 32] {
        &self.hash
    }

    pub fn parts(&self) -> usize {
        self.len.div_ceil(self.part)
    }

    /// Parts that have left at least once, and all.
    pub fn progress(&self) -> (usize, usize) {
        (self.reached, self.parts())
    }

    /// Ends it and gives the buffer back, for the next one.
    pub fn into_buffer(self) -> &'b mut [u8] {
        self.buf
    }

    fn body(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    fn part(&self, i: usize) -> Option<&[u8]> {
        self.body().chunks(self.part).nth(i)
    }

    /// The part hashes of one block, joined.
    fn map(&self, block: usize) -> ([u8; 4 * MAP_BLOCK], usize) {
        let mut map = [0; 4 * MAP_BLOCK];
        let mut n = 0;
        let parts = self.body().chunks(self.part).skip(block * MAP_BLOCK);
        for (m, p) in map.as_chunks_mut::<4>().0.iter_mut().zip(parts) {
            *m = part_hash(p, &self.random);
            n += 4;
        }
        (map, n)
    }

    /// Tells the other side about it. Repeat after a while if nothing comes back, but
    /// not for ever: give up after some tries, as with [`Self::ask_proof`].
    pub fn offer(&self, link: &Link, rng: &mut impl Random) -> Result<PacketBuf, Error> {
        let (kind, id) = match &self.purpose {
            Purpose::Data => (0, None),
            Purpose::Request(id) => (REQUEST, Some(id)),
            Purpose::Response(id) => (RESPONSE, Some(id)),
        };
        let (map, n) = self.map(0);
        let mut b = [0; crate::link::MAX_DATA];
        let mut w = Writer::new(&mut b);
        w.map(11).str("t").uint(self.len as u32).str("d").uint(self.size);
        w.str("n").uint(self.parts() as u32).str("h").bin(&self.hash).str("r").bin(&self.random);
        let Segment { number, count, whole } = &self.segment;
        w.str("o").bin(whole).str("i").uint(*number).str("l").uint(*count).str("q");
        match id {
            Some(id) => w.bin(id),
            None => w.nil(),
        };
        let segment = if *count > 1 { SEGMENT } else { 0 };
        w.str("f").uint((ENCRYPTED | segment | kind).into()).str("m").bin(&map[..n]);
        let len = w.finish()?;
        link.seal(context::RESOURCE_OFFER, &[&b[..len]], rng)
    }

    /// The receiver's request for parts, as content of context
    /// [`context::RESOURCE_REQUEST`]. Send every packet of the returned [`Wanted`].
    /// Requests for another resource give [`Error::Unexpected`]: ignore them, a late one
    /// for the resource or segment before is normal.
    pub fn wanted<'r>(&mut self, request: &'r [u8]) -> Result<Wanted<'r>, Error> {
        let (&more, rest) = request.split_first().ok_or(Error::Malformed)?;
        let (last, rest) = if more == 0xff {
            let (l, rest) = rest.split_first_chunk::<4>().ok_or(Error::Malformed)?;
            (Some(*l), rest)
        } else {
            (None, rest)
        };
        let (hash, parts) = rest.split_first_chunk::<32>().ok_or(Error::Malformed)?;
        if *hash != self.hash {
            return Err(Error::Unexpected);
        }
        Ok(Wanted { parts, last })
    }

    /// The next packet for a request, or none when all are sent. [`Error::NoAnswer`]
    /// if the receiver has asked for much more than there is: then cancel.
    pub fn answer(&mut self, link: &Link, w: &mut Wanted, rng: &mut impl Random) -> Result<Option<PacketBuf>, Error> {
        while let Some((want, rest)) = w.parts.split_first_chunk::<4>() {
            w.parts = rest;
            if let Some(i) = self.find(want) {
                self.left = self.left.checked_sub(1).ok_or(Error::NoAnswer)?;
                self.next = i + 1;
                self.reached = self.reached.max(self.next);
                let part = self.part(i).unwrap_or(&[]);
                return link.plain(Kind::Data, context::RESOURCE_PART, &[part]).map(Some);
            }
        }
        let Some(last) = w.last.take() else { return Ok(None) };
        self.left = self.left.checked_sub(1).ok_or(Error::NoAnswer)?;
        let block = self.find(&last).ok_or(Error::Malformed)? / MAP_BLOCK + 1;
        let (map, n) = self.map(block);
        let mut head = [0; 8];
        let mut w = Writer::new(&mut head);
        w.array(2).uint(block as u32);
        // The map's own header; its bytes follow without a second copy.
        if n < 256 {
            w.raw(&[0xc4, n as u8])
        } else {
            w.raw(&[0xc5, 1, n as u8])
        };
        let len = w.finish()?;
        link.seal(context::RESOURCE_MAP, &[&self.hash, &head[..len], &map[..n]], rng).map(Some)
    }

    /// Parts are asked for nearly in order, so the search starts after the last one found.
    fn find(&self, want: &PartHash) -> Option<usize> {
        let (n, from) = (self.parts(), self.next.saturating_sub(MAP_BLOCK));
        (0..n).map(|i| (from + i) % n).find(|&i| self.part(i).is_some_and(|p| part_hash(p, &self.random) == *want))
    }

    /// Asks for the proof once more, when all parts are sent and it does not come.
    pub fn ask_proof(&self, link: &Link) -> Result<PacketBuf, Error> {
        let proof = link.theirs(Kind::Proof, context::RESOURCE_PROOF, &[&self.hash, &self.proof])?;
        link.plain(Kind::Data, context::REPEAT, &[&proof.hash()])
    }

    /// Whether this proof, from [`crate::link::Event::ResourceProof`], shows complete arrival.
    pub fn proven(&self, proof: &[u8]) -> bool {
        proof.split_at_checked(32).is_some_and(|(h, p)| *h == self.hash && *p == self.proof)
    }

    /// The packet that tells the receiver that nothing more comes.
    pub fn cancel(&self, link: &Link, rng: &mut impl Random) -> Result<PacketBuf, Error> {
        link.seal(context::RESOURCE_CANCEL, &[&self.hash], rng)
    }
}

/// What is left to send for one request.
#[derive(Clone, Copy, Debug)]
pub struct Wanted<'r> {
    parts: &'r [u8],
    last: Option<PartHash>,
}

impl Wanted<'_> {
    /// Hashes at the end of the request that are still to be answered. `None`
    /// when nothing is left. Whoever has no room for more packets now keeps
    /// the request, and takes out the others before the next [`Outgoing::wanted`].
    pub fn left(&self) -> Option<usize> {
        (!self.parts.is_empty() || self.last.is_some()).then_some(self.parts.len() / 4)
    }
}

/// An offer from the other side.
#[derive(Clone, Copy, Debug)]
pub struct Offer<'a> {
    pub hash: [u8; 32],
    pub purpose: Purpose,
    /// Bytes of data, after decompression. If there are several segments: of all of them.
    pub size: u32,
    /// Bytes to transfer: the size of the buffer for [`Incoming::accept`].
    pub transfer: u32,
    pub compressed: bool,
    pub segment: Segment,
    parts: u32,
    random: [u8; 4],
    map: &'a [u8],
}

impl<'a> Offer<'a> {
    /// Reads content of context [`context::RESOURCE_OFFER`].
    pub fn parse(plain: &'a [u8]) -> Result<Self, Error> {
        let mut r = Reader(plain);
        let (mut transfer, mut size, mut parts, mut flags) = (None, None, None, None);
        let (mut number, mut count, mut whole) = (Some(1), Some(1), None);
        let (mut hash, mut random, mut id, mut map) = (None, None, None, None);
        for _ in 0..r.map()? {
            let key = r.bytes()?;
            let mut value = Reader(r.skip()?);
            let v = value.next()?;
            let int = || v.number().filter(|n| (0.0..4e9).contains(n)).map(|n| n as u32);
            match key {
                b"t" => transfer = int(),
                b"d" => size = int(),
                b"n" => parts = int(),
                b"i" => number = int(),
                b"l" => count = int(),
                b"o" => whole = v.bytes().and_then(|b| b.try_into().ok()),
                b"f" => flags = int(),
                b"h" => hash = v.bytes().and_then(|b| b.try_into().ok()),
                b"r" => random = v.bytes().and_then(|b| b.try_into().ok()),
                b"q" => id = v.bytes().and_then(|b| b.try_into().ok()),
                b"m" => map = v.bytes(),
                _ => {}
            }
        }
        let flags = flags.and_then(|f| u8::try_from(f).ok()).ok_or(Error::Malformed)?;
        if flags & !(ENCRYPTED | COMPRESSED | SEGMENT | REQUEST | RESPONSE) != 0 || flags & 1 == 0 {
            return Err(Error::Unsupported);
        }
        if !(1..=count.unwrap_or(0)).contains(&number.unwrap_or(0)) || (flags & SEGMENT != 0) != (count > Some(1)) {
            return Err(Error::Malformed);
        }
        let purpose = match (flags & REQUEST != 0, flags & RESPONSE != 0, id) {
            (false, false, _) => Purpose::Data,
            (true, false, Some(id)) => Purpose::Request(id),
            (false, true, Some(id)) => Purpose::Response(id),
            _ => return Err(Error::Malformed),
        };
        let all = || {
            Some(Self {
                hash: hash?,
                purpose,
                size: size?,
                transfer: transfer?,
                compressed: flags & COMPRESSED != 0,
                segment: Segment { number: number?, count: count?, whole: whole.or(hash)? },
                parts: parts?,
                random: random?,
                map: map?,
            })
        };
        all().ok_or(Error::Malformed)
    }

    /// Says no.
    pub fn refuse(&self, link: &Link, rng: &mut impl Random) -> Result<PacketBuf, Error> {
        link.seal(context::RESOURCE_REFUSE, &[&self.hash], rng)
    }
}

/// Parts asked for at once: at first, and at most.
const WINDOW: (u8, u8) = (4, 12);
/// Unanswered requests before giving up.
const TRIES: u8 = 8;

/// A resource on its way in, of at most `P` parts of 464 bytes. Takes 5 bytes
/// for each part besides the caller's buffer.
///
/// Anybody with a link can offer one, and so occupy the buffer. [`Self::request`] ends
/// it after 8 requests in a row without any progress, or after one for every four parts, and
/// 8, in all. What is offered meanwhile has to wait or be refused: who comes later does not
/// push out who is there. Of a resource in many [`Segment`]s only the caller knows how much has come: refuse
/// it if there is no room for the [`Offer::size`] of the whole, and stop when more than that arrives.
pub struct Incoming<'b, const P: usize> {
    buf: &'b mut [u8],
    size: u32,
    pub purpose: Purpose,
    pub segment: Segment,
    compressed: bool,
    hash: [u8; 32],
    random: [u8; 4],
    map: [PartHash; P],
    have: [bool; P],
    parts: usize,
    /// Parts whose hash is known.
    mapped: usize,
    /// All parts before this one have arrived.
    first: usize,
    /// End of the range last asked for.
    asked: usize,
    part: usize,
    window: u8,
    tries: u8,
    /// Requests without progress that may still be made in all.
    patience: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Wait for more.
    Waiting,
    /// Everything asked for is here: send [`Incoming::request`].
    Ask,
    /// All parts are here: call [`Incoming::finish`].
    Complete,
}

impl<'b, const P: usize> Incoming<'b, P> {
    /// Accepts an offer into a buffer of at least `offer.transfer` bytes.
    pub fn accept(offer: &Offer, link: &Link, buf: &'b mut [u8]) -> Result<Self, Error> {
        let (parts, part) = (offer.parts as usize, link.part_size());
        let buf = buf.get_mut(..offer.transfer as usize).ok_or(Error::Full)?;
        if parts > P {
            return Err(Error::Full);
        }
        if parts == 0 || parts != buf.len().div_ceil(part) {
            return Err(Error::Malformed);
        }
        let mut s = Self {
            buf,
            size: offer.size,
            purpose: offer.purpose,
            segment: offer.segment,
            compressed: offer.compressed,
            hash: offer.hash,
            random: offer.random,
            map: [[0; 4]; P],
            have: [false; P],
            parts,
            mapped: 0,
            first: 0,
            asked: 0,
            part,
            window: WINDOW.0,
            tries: 0,
            patience: usize::from(TRIES) + parts / 4,
        };
        s.add_map(0, offer.map)?;
        Ok(s)
    }

    pub fn hash(&self) -> &[u8; 32] {
        &self.hash
    }

    /// Bytes that have arrived, about, and bytes to come.
    pub fn progress(&self) -> (usize, usize) {
        (self.have.iter().filter(|h| **h).count() * self.part, self.buf.len())
    }

    fn add_map(&mut self, block: usize, map: &[u8]) -> Result<(), Error> {
        if block * MAP_BLOCK != self.mapped || map.len() > 4 * MAP_BLOCK || !map.len().is_multiple_of(4) {
            return Err(Error::Malformed);
        }
        let end = self.mapped + map.len() / 4;
        if map.is_empty() || end > self.parts || (end < self.parts && !end.is_multiple_of(MAP_BLOCK)) {
            return Err(Error::Malformed);
        }
        self.map[self.mapped..end].copy_from_slice(map.as_chunks::<4>().0);
        self.mapped = end;
        Ok(())
    }

    /// Asks for the next missing parts. Also to be called when [`Self::part`] or
    /// [`Self::more_map`] says so, and again after a time without progress.
    pub fn request(&mut self, link: &Link, rng: &mut impl Random) -> Result<PacketBuf, Error> {
        if self.tries >= TRIES {
            return Err(Error::NoAnswer);
        }
        self.tries += 1;
        if self.tries > 1 {
            self.patience = self.patience.checked_sub(1).ok_or(Error::NoAnswer)?;
            self.window = (self.window / 2).max(1);
        }
        let mut want = [0; 4 * WINDOW.1 as usize];
        let mut n = 0;
        self.asked = self.first;
        for i in self.first..self.mapped {
            if n == 4 * self.window as usize {
                break;
            }
            self.asked = i + 1;
            if !self.have[i] {
                want[n..n + 4].copy_from_slice(&self.map[i]);
                n += 4;
            }
        }
        // Hashes are running out: ask for the next block along with the last parts of this one.
        let more = self.asked == self.mapped && self.mapped < self.parts;
        let last = self.map[self.mapped - 1];
        let head: &[u8] = if more { &[0xff, last[0], last[1], last[2], last[3]] } else { &[0] };
        link.seal(context::RESOURCE_REQUEST, &[head, &self.hash, &want[..n]], rng)
    }

    /// Takes in [`crate::link::Event::Part`].
    pub fn part(&mut self, data: &[u8]) -> Progress {
        let hash = part_hash(data, &self.random);
        let found = (self.first..self.mapped).find(|&i| !self.have[i] && self.map[i] == hash);
        if let Some(i) = found {
            let at = i * self.part;
            let end = (at + self.part).min(self.buf.len());
            if data.len() == end - at {
                self.buf[at..end].copy_from_slice(data);
                self.have[i] = true;
                self.tries = 0;
            }
        }
        self.advance()
    }

    fn advance(&mut self) -> Progress {
        while self.first < self.parts && self.have[self.first] {
            self.first += 1;
        }
        if self.first == self.parts {
            return Progress::Complete;
        }
        if self.first < self.asked || self.asked == self.mapped {
            // Parts, or the next hashes, are still under way.
            return Progress::Waiting;
        }
        self.window = (self.window + 1).min(WINDOW.1);
        Progress::Ask
    }

    /// Takes in content of context [`context::RESOURCE_MAP`].
    pub fn more_map(&mut self, plain: &[u8]) -> Result<Progress, Error> {
        let (hash, rest) = plain.split_first_chunk::<32>().ok_or(Error::Malformed)?;
        if *hash != self.hash {
            return Err(Error::Unexpected);
        }
        let mut r = Reader(rest);
        if r.array()? != 2 {
            return Err(Error::Malformed);
        }
        let block = r.next()?.number().ok_or(Error::Malformed)? as usize;
        if block.checked_mul(MAP_BLOCK).is_none_or(|b| b < self.mapped) {
            // The same block once more, after a repeated request.
            return Ok(Progress::Waiting);
        }
        self.add_map(block, r.bytes()?)?;
        self.tries = 0;
        Ok(self.advance())
    }

    /// Decrypts, unpacks and checks the whole, and returns it with the proof to
    /// send. `space` is needed for compressed data only; see [`Space`].
    pub fn finish<'o>(self, link: &mut Link, space: Space<'o>) -> Result<(&'o [u8], PacketBuf), Error>
    where
        'b: 'o,
    {
        if self.first != self.parts {
            return Err(Error::Unexpected);
        }
        let plain = open_in_place(link.key(), self.buf)?;
        let packed = &*plain.get_mut(SALT..).ok_or(Error::Malformed)?;
        let single = self.segment.count == 1;
        let data = if self.compressed {
            // The size of a segment is not told, only that of the whole.
            let size = if single { self.size as usize } else { space.out.len().min(self.size as usize) };
            let out = space.out.get_mut(..size).ok_or(Error::Full)?;
            let n = bunzip::unpack(packed, space.work, out)?;
            &out[..n]
        } else {
            packed
        };
        if (single && data.len() != self.size as usize) || sha256(&[data, &self.random]) != self.hash {
            return Err(Error::Forged);
        }
        let proof = sha256(&[data, &self.hash]);
        link.completed(&self.hash, &proof);
        Ok((data, link.resource_proof()?))
    }
}

/// Room to unpack compressed data: `out` for the data, and one number in
/// `work` for each byte of it. The sender decides whether it compresses, so a
/// receiver has to have this ready. Leave both empty to refuse such data.
#[derive(Default)]
pub struct Space<'o> {
    pub work: &'o mut [u32],
    pub out: &'o mut [u8],
}
