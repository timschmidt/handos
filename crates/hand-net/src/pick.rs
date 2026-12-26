//! An area out of a PMTiles file on a server, without loading the rest: the
//! device reads the directories and then the tiles it needs by ranges, and
//! writes them as a `.hmap`.
//!
//! The file must hold vector tiles of the Protomaps basemap. Its address is
//! the owner's; what [`crate::tiles`] forbids is refused here too.
//!
//! It takes one request for each tile, over one connection: a region of 30 km
//! has some 2000. `cargo xtask maps build` on a PC gives the better map (see
//! `hand_map::make`).
//!
//! After a break it goes on with the tile it was at.

use embassy_time::Timer;
use embedded_nal_async::{Dns, TcpConnect};
use hand_books::inflate::{Inflate, Scratch, Status};
use hand_map::format::{HEADER_LEN, Header, Kind, LatLon, Level, MAX_TILE};
use hand_map::gpx::parse_time;
use hand_map::make::{Names, Part, Point, Work, ZOOMS, tile, tiles};
use hand_map::pmtiles::{self, Compression, MAX_DEPTH, Span, entries, tile_id};
use sha2::{Digest, Sha256};

use crate::Error;
use crate::http::{Client, Get, MAX_TAG};
use crate::maps::{Card, Note, has_room};
use crate::tiles::Purpose::Keep;
use crate::url::Text;

/// Tiles of one map, all zooms together: about 100 km by 100 km.
pub const MAX_TILES: usize = 16 * 1024;
/// Longest title, in bytes.
pub const MAX_TITLE: usize = 100;
const ATTRIBUTION: &str = "© OpenStreetMap contributors, ODbL (openstreetmap.org/copyright)";
/// Tiles between two moments at which the card is up to date.
const STRIDE: usize = 64;
/// Bits for the number of a tile in the list of what is wanted.
const INDEX_BITS: u32 = MAX_TILES.ilog2();
/// Bits for a length in the plan: tiles up to 16 MB, files up to 1 TB.
const LEN_BITS: u32 = 24;

/// Work memory, 1.7 MB: for PSRAM, and only while it is needed.
pub struct Memory {
    scratch: [u8; hand_books::inflate::SCRATCH],
    /// The first directory.
    root: [u8; 64 * 1024],
    /// The other directories, then the unpacked tile, then the names. Of a
    /// longer tile the last layers are missing.
    source: [u8; 1024 * 1024],
    want: [u64; MAX_TILES],
    plan: [u64; MAX_TILES],
    list: [u32; 64 * 1024],
    points: [Point; 4096],
    tile: [u8; MAX_TILE],
}

impl Memory {
    pub const fn new() -> Self {
        Self {
            scratch: [0; _],
            root: [0; _],
            source: [0; _],
            want: [0; _],
            plan: [0; _],
            list: [0; _],
            points: [Point::NONE; _],
            tile: [0; _],
        }
    }
}

impl Default for Memory {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Wish<'a> {
    /// The PMTiles file.
    pub url: &'a str,
    /// For the owner; the first line of the map's text.
    pub title: &'a str,
    /// South-west and north-east corner.
    pub min: LatLon,
    pub max: LatLon,
    /// How many of the zooms that a map can have, from the first; all of them
    /// have paths and buildings.
    pub zooms: u8,
}

/// Bytes of an ordinary tile at each of the zooms. They are a guess that comes
/// to what `cargo xtask maps build` made of Massachusetts, 118 MB; the middle of
/// a city has several times as much.
const USUAL: [u64; ZOOMS.len()] = [40_000, 20_000, 12_000, 6_000, 3_000];

/// What an area comes to, before anything is asked: its tiles, and roughly its
/// bytes. `None` if it is too large for one map, or empty.
pub fn estimate(min: LatLon, max: LatLon, zooms: u8) -> Option<(u32, u64)> {
    if min.lat >= max.lat || min.lon >= max.lon {
        return None;
    }
    let (mut count, mut bytes) = (0, 0);
    for (&zoom, usual) in ZOOMS.iter().zip(USUAL).take(zooms.into()) {
        let (x, y) = tiles(zoom, min, max);
        let n = (u64::from(x.1 - x.0) + 1) * (u64::from(y.1 - y.0) + 1);
        // Of the tiles at the edge only a part is wanted, but all is loaded.
        (count, bytes) = (count + n, bytes + n * usual);
    }
    (1..=MAX_TILES as u64).contains(&count).then_some((count as u32, bytes))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    pub tiles: u32,
    /// Tiles that were damaged and are empty now.
    pub damaged: u32,
    /// Names that are on the map but cannot be searched.
    pub unsearchable: u32,
}

/// Unpacks gzip as it comes.
struct Gunzip {
    head: Head,
    flags: u8,
    /// Bytes seen of the present field.
    n: usize,
    extra: usize,
    inflate: Inflate,
    done: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Head {
    Fixed,
    ExtraLen,
    Extra,
    Name,
    Comment,
    Sum,
    Body,
}

impl Gunzip {
    fn new() -> Self {
        Self { head: Head::Fixed, flags: 0, n: 0, extra: 0, inflate: Inflate::new(), done: false }
    }

    /// The field that follows, if the flags say that it is there.
    fn next(&mut self) {
        self.n = 0;
        self.head = match self.head {
            Head::Fixed if self.flags & 4 != 0 => Head::ExtraLen,
            Head::ExtraLen if self.extra > 0 => Head::Extra,
            Head::Fixed | Head::ExtraLen | Head::Extra if self.flags & 8 != 0 => Head::Name,
            Head::Fixed | Head::ExtraLen | Head::Extra | Head::Name if self.flags & 16 != 0 => Head::Comment,
            Head::Sum | Head::Body => Head::Body,
            _ if self.flags & 2 != 0 => Head::Sum,
            _ => Head::Body,
        };
    }

    fn head(&mut self, b: u8) -> Option<()> {
        let n = self.n;
        self.n += 1;
        let over = match self.head {
            Head::Fixed => {
                let right = match n {
                    0 => b == 0x1f,
                    1 => b == 0x8b,
                    2 => b == 8,
                    3 => {
                        self.flags = b;
                        b < 32
                    }
                    _ => true,
                };
                right.then_some(n == 9)?
            }
            Head::ExtraLen => {
                self.extra |= usize::from(b) << (8 * n);
                n == 1
            }
            Head::Extra => n + 1 == self.extra,
            Head::Name | Head::Comment => b == 0,
            Head::Sum => n == 1,
            Head::Body => true,
        };
        if over {
            self.next();
        }
        Some(())
    }

    /// Adds what comes out of `data` to `out` behind the first `len` bytes.
    /// What does not fit is dropped. `None` for damage.
    fn feed(&mut self, scratch: &mut Scratch<'_>, mut data: &[u8], out: &mut [u8], len: &mut usize) -> Option<()> {
        while self.head != Head::Body {
            let Some((b, rest)) = data.split_first() else { return Some(()) };
            self.head(*b)?;
            data = rest;
        }
        while !self.done && *len < out.len() {
            let run = self.inflate.run(scratch, data, false, out.len() - *len).ok()?;
            let (a, b) = self.inflate.made(scratch, run.made);
            for part in [a, b] {
                out.get_mut(*len..*len + part.len())?.copy_from_slice(part);
                *len += part.len();
            }
            data = data.get(run.used..)?;
            match run.status {
                Status::Done => self.done = true,
                Status::More => break,
                Status::Full => {}
            }
        }
        Some(())
    }
}

/// The file on the server.
struct Source<'s> {
    url: &'s str,
    tag: Text<MAX_TAG>,
}

/// What came out of a range.
struct Unpacked {
    len: usize,
    /// It is not all there, because it did not fit.
    cut: bool,
}

impl Source<'_> {
    /// Load a range and unpack it into `out`. Damage is [`Error::Damaged`].
    async fn load<'a, T: TcpConnect + 'a, D: Dns>(
        &self,
        client: &mut Client<'a, T, D>,
        span: Span,
        packing: Compression,
        scratch: &mut [u8],
        out: &mut [u8],
    ) -> Result<Unpacked, Error> {
        if packing == Compression::Other {
            return Err(Error::Unusable);
        }
        if span.len == 0 {
            return Ok(Unpacked { len: 0, cut: false });
        }
        // The file says how long it is, and it may lie.
        if span.len >> LEN_BITS != 0 {
            return Err(Error::Unusable);
        }
        let mut reply =
            client.get(&Get::new(self.url, Keep).range(span.at, Some(span.len)).tag(self.tag.as_str())).await?;
        let mut scratch = Scratch::new(scratch).ok_or(Error::Damaged)?;
        let mut gunzip = Gunzip::new();
        let mut piece = [0; 1024];
        let (mut len, mut got, mut fine, mut cut) = (0, 0, true, false);
        // Read to the end in any case, so that the connection can stay.
        loop {
            let n = reply.read(&mut piece).await?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if packing == Compression::Gzip {
                fine = fine && gunzip.feed(&mut scratch, &piece[..n], out, &mut len).is_some();
            } else {
                let fits = n.min(out.len() - len);
                out[len..len + fits].copy_from_slice(&piece[..fits]);
                len += fits;
                cut |= fits < n;
            }
        }
        if got != span.len {
            // The file is shorter than its directory says.
            return Err(Error::Damaged);
        }
        let ended = packing == Compression::None || gunzip.done;
        cut |= !ended && len == out.len();
        if fine && (ended || cut) { Ok(Unpacked { len, cut }) } else { Err(Error::Damaged) }
    }

    /// A directory must be complete.
    async fn directory<'a, T: TcpConnect + 'a, D: Dns>(
        &self,
        client: &mut Client<'a, T, D>,
        span: Span,
        packing: Compression,
        scratch: &mut [u8],
        out: &mut [u8],
    ) -> Result<usize, Error> {
        // Packed it is hardly longer than unpacked, where it has to fit.
        if span.len > out.len() as u64 + 1024 {
            return Err(Error::Unusable);
        }
        let got = self.load(client, span, packing, scratch, out).await?;
        if got.cut || entries(&out[..got.len]).next().is_none() { Err(Error::Unusable) } else { Ok(got.len) }
    }
}

/// A range that is given from the start of a section.
fn within(section: Span, s: Span) -> Result<Span, Error> {
    let inside = s.at.checked_add(s.len).is_some_and(|end| end <= section.len);
    let at = section.at.checked_add(s.at).filter(|_| inside).ok_or(Error::Damaged)?;
    Ok(Span { at, len: s.len })
}

/// Goes through a directory for the wanted tiles from number `from` of the
/// sorted list on. Stops at the first one that is in another directory, and
/// returns that and its number.
fn scan(
    directory: &[u8],
    section: Span,
    want: &[u64],
    plan: &mut [u64],
    from: usize,
) -> Result<(usize, Option<Span>), Error> {
    let mut n = from;
    let id = |n: usize| want.get(n).map(|w| w >> INDEX_BITS);
    let mut all = entries(directory).peekable();
    while let Some(e) = all.next() {
        let next = all.peek().map(|n| n.id);
        // Not in the file: a tile of plain sea, or outside.
        while id(n).is_some_and(|i| i < e.id) {
            n += 1;
        }
        let Some(first) = id(n) else { return Ok((n, None)) };
        if e.run == 0 {
            if next.is_none_or(|next| first < next) {
                return Ok((n, Some(e.span)));
            }
            continue;
        }
        while id(n).is_some_and(|i| i - e.id < e.run) {
            let span = within(section, e.span)?;
            let index = want[n] as usize & (MAX_TILES - 1);
            if span.at >> (64 - LEN_BITS) == 0 && span.len >> LEN_BITS == 0 {
                plan[index] = span.at << LEN_BITS | span.len;
            }
            n += 1;
        }
    }
    Ok((want.len(), None))
}

/// How the new file is laid out.
struct Layout {
    header: Header,
    text: Text<{ MAX_TITLE + 80 }>,
    /// Tiles in all.
    tiles: usize,
}

impl Layout {
    fn new(wish: &Wish<'_>, from: &pmtiles::Header) -> Result<Self, Error> {
        if wish.min.lat >= wish.max.lat || wish.min.lon >= wish.max.lon || from.min_zoom > from.max_zoom {
            return Err(Error::Unusable);
        }
        let mut text = Text::new();
        for part in [wish.title.lines().next().unwrap_or(""), "\n", ATTRIBUTION] {
            text.push(part).ok_or(Error::Unusable)?;
        }
        let mut header = Header { min: wish.min, max: wish.max, text: HEADER_LEN as u32, ..Header::default() };
        header.text_len = text.as_str().len() as u16;
        let mut at = HEADER_LEN as u32 + u32::from(header.text_len);
        let mut count = 0;
        let stored = ZOOMS.iter().take(wish.zooms.into()).filter(|&&z| z.min(from.max_zoom) >= from.min_zoom);
        for (level, &zoom) in header.levels.iter_mut().zip(stored) {
            let (x, y) = tiles(zoom, wish.min, wish.max);
            let (w, h) = (u64::from(x.1 - x.0) + 1, u64::from(y.1 - y.0) + 1);
            count += w * h;
            if count > MAX_TILES as u64 {
                return Err(Error::TooLarge);
            }
            let l = Level { zoom, x0: x.0, y0: y.0, w: w as u16, h: h as u16, directory: at };
            at += 4 * (l.tiles() + 1);
            *level = Some(l);
        }
        header.tiles = at;
        Ok(Self { header, text, tiles: count as usize })
    }

    /// Every tile: its number, level, column and row.
    fn all(&self) -> impl Iterator<Item = (usize, Level, u32, u32)> + '_ {
        let one = |l: Level| (0..l.tiles()).map(move |i| (l, l.x0 + i % u32::from(l.w), l.y0 + i / u32::from(l.w)));
        self.header.levels.iter().flatten().flat_map(move |l| one(*l)).enumerate().map(|(n, (l, x, y))| (n, l, x, y))
    }

    /// The tile of the source from which one of ours is made.
    fn source(from: &pmtiles::Header, l: &Level, x: u32, y: u32) -> (u8, u32, u32, Part) {
        let z = l.zoom.min(from.max_zoom);
        let deeper = l.zoom - z;
        let rest = |v: u32| v & ((1 << deeper) - 1);
        (z, x >> deeper, y >> deeper, Part { deeper, x: rest(x), y: rest(y) })
    }
}

/// The file on the card while tiles are added.
struct Growing {
    /// Tiles done.
    done: usize,
    /// Those whose entries are in the directory on the card.
    noted: usize,
    /// Length of the tile section.
    end: u32,
    largest: u32,
    damaged: u32,
}

impl Growing {
    /// Bring the card up to date; `starts` has the places of the new tiles.
    async fn save(
        &mut self,
        card: &mut impl Card,
        layout: &Layout,
        starts: &[u64],
        note: &mut Note,
    ) -> Result<(), Error> {
        let mut first = 0;
        for l in layout.header.levels.iter().flatten() {
            let count = l.tiles() as usize;
            let (from, to) = (self.noted.max(first), self.done.min(first + count));
            let mut b = [0; 256];
            let mut n = 0;
            let mut at = u64::from(l.directory) + 4 * from.saturating_sub(first) as u64;
            for start in &starts[from.min(to)..to] {
                b[n..n + 4].copy_from_slice(&(*start as u32).to_le_bytes());
                n += 4;
                if n == b.len() {
                    card.write(at, &b).await?;
                    (at, n) = (at + n as u64, 0);
                }
            }
            if from < to {
                // The end of the last tile; the next one may overwrite it.
                let end = starts.get(to).filter(|_| to < self.done).map_or(self.end, |s| *s as u32);
                card.write(at, &b[..n]).await?;
                card.write(at + n as u64, &end.to_le_bytes()).await?;
            }
            first += count;
        }
        card.flush().await?;
        self.noted = self.done;
        note.counts = [self.done as u32, self.end, self.largest, self.damaged];
        note.save(card).await?;
        Ok(())
    }
}

/// Lets others go on, and whoever wants to drop us.
async fn breathe() {
    Timer::after_ticks(0).await;
}

/// Make the map. After an error for which [`Error::passes`] says yes, call
/// again, even after a restart: it goes on where it was. `progress` gets the
/// tiles done and all.
///
/// Whoever needs `memory` drops the future. That can take as long as one tile
/// takes to make, so `stop` is asked meanwhile: while it says true, this waits.
pub async fn pick<'a, T: TcpConnect + 'a, D: Dns>(
    client: &mut Client<'a, T, D>,
    wish: &Wish<'_>,
    card: &mut impl Card,
    memory: &mut Memory,
    mut progress: impl FnMut(usize, usize),
    stop: impl Fn() -> bool,
) -> Result<Picked, Error> {
    let m = memory;
    let mut source = Source { url: wish.url, tag: Text::new() };
    let mut head = [0; pmtiles::HEADER_LEN];
    {
        let mut reply = client.get(&Get::new(wish.url, Keep).range(0, Some(head.len() as u64))).await?;
        if reply.read_all(&mut head).await?.len() < pmtiles::HEADER_LEN {
            return Err(Error::Unusable);
        }
        source.tag = reply.answer.tag;
    }
    let from = pmtiles::Header::decode(&head).filter(|h| h.vector).ok_or(Error::Unusable)?;
    let mut layout = Layout::new(wish, &from)?;

    // Where the tiles are.
    for (n, l, x, y) in layout.all() {
        let (z, x, y, _) = Layout::source(&from, &l, x, y);
        m.want[n] = tile_id(z, x, y) << INDEX_BITS | n as u64;
        m.plan[n] = 0;
    }
    let want = &mut m.want[..layout.tiles];
    want.sort_unstable();
    let root = source.directory(client, from.root, from.packing, &mut m.scratch, &mut m.root).await?;
    let mut n = 0;
    while n < want.len() {
        let (mut leaf, mut depth);
        (n, leaf) = scan(&m.root[..root], from.tiles, want, &mut m.plan, n)?;
        depth = 1;
        while let Some(span) = leaf {
            depth += 1;
            if depth > MAX_DEPTH {
                return Err(Error::Damaged);
            }
            let span = within(from.leaves, span)?;
            let len = source.directory(client, span, from.packing, &mut m.scratch, &mut m.source).await?;
            let before = n;
            (n, leaf) = scan_leaf(&m.source[..len], &from, want, &mut m.plan, n)?;
            if leaf.is_none() && n == before {
                // Not there, although the directory above says so.
                n += 1;
            }
        }
    }
    // Several of ours can come from one of theirs: count it at its first.
    let first = |l: &Level, x: u32, y: u32| {
        let part = Layout::source(&from, l, x, y).3;
        (part.x == 0 || x == l.x0) && (part.y == 0 || y == l.y0)
    };
    let of =
        |(n, l, x, y): (usize, Level, u32, u32)| if first(&l, x, y) { m.plan[n] & ((1 << LEN_BITS) - 1) } else { 0 };
    let packed: u64 = layout.all().map(of).sum();
    if packed == 0 {
        // The file has nothing here.
        return Err(Error::Unusable);
    }

    // Go on, or begin.
    let mut about = Sha256::new().chain_update(b"pick");
    for part in [wish.url, wish.title] {
        about.update((part.len() as u32).to_le_bytes());
        about.update(part);
    }
    for v in [wish.min.lat, wish.min.lon, wish.max.lat, wish.max.lon] {
        about.update(v.to_le_bytes());
    }
    about.update([wish.zooms]);
    let about = about.finalize().into();
    let start = u64::from(layout.header.tiles);
    let len = card.len().await?;
    let old = Note::load(card).await?.filter(|o| {
        let fits = o.counts[0] as usize <= layout.tiles && len >= start + u64::from(o.counts[1]);
        o.about == about && o.tag == source.tag && !o.tag.is_empty() && fits && o.counts[0] > 0
    });
    let mut note = old.unwrap_or(Note { about, tag: source.tag, counts: [0; 4] });
    let [done, end, largest, damaged] = note.counts;
    let mut g = Growing { done: done as usize, noted: done as usize, end, largest, damaged };
    if old.is_none() {
        card.discard().await?;
        // Ours are about as long as theirs, which are packed; never sure.
        has_room(card, packed * 2 + start + m.source.len() as u64).await?;
        // The real header comes last, so an unfinished file is no map.
        card.write(0, &[0; HEADER_LEN]).await?;
        card.write(HEADER_LEN as u64, layout.text.as_str().as_bytes()).await?;
        let mut at = HEADER_LEN as u64 + u64::from(layout.header.text_len);
        while at < start {
            let n = (start - at).min(512);
            card.write(at, &[0; 512][..n as usize]).await?;
            at += n;
        }
    }

    // The tiles.
    let mut loaded = (0, Unpacked { len: 0, cut: false });
    for (n, l, x, y) in layout.all().skip(g.done) {
        progress(n, layout.tiles);
        let (_, _, _, part) = Layout::source(&from, &l, x, y);
        let span = m.plan[n];
        let mut len = 0;
        if span != 0 && span != loaded.0 {
            loaded.0 = 0;
            let s = Span { at: span >> LEN_BITS, len: span & ((1 << LEN_BITS) - 1) };
            match source.load(client, s, from.tile_packing, &mut m.scratch, &mut m.source).await {
                Ok(u) => loaded = (span, u),
                Err(Error::Damaged) => g.damaged += 1,
                Err(e) => {
                    g.save(card, &layout, &m.plan, &mut note).await?;
                    if e == Error::Changed {
                        // The old half and the new one do not belong together.
                        card.discard().await?;
                    }
                    return Err(e);
                }
            }
        }
        if span != 0 && span == loaded.0 {
            let work = &mut Work { list: &mut m.list, points: &mut m.points, stop: &stop };
            len = loop {
                let made = tile(&m.source[..loaded.1.len], l.zoom, part, work, &mut m.tile);
                if !made.stopped {
                    break made.len;
                }
                breathe().await;
            };
        }
        // From here on the place in our file.
        m.plan[n] = g.end.into();
        if len > 0 {
            card.write(start + u64::from(g.end), &m.tile[..len]).await?;
        }
        g.end =
            g.end.checked_add(len as u32).filter(|e| start + u64::from(*e) < 4_000_000_000).ok_or(Error::TooLarge)?;
        g.largest = g.largest.max(len as u32);
        g.done = n + 1;
        if g.done.is_multiple_of(STRIDE) || g.done == layout.tiles {
            g.save(card, &layout, &m.plan, &mut note).await?;
        }
    }
    progress(layout.tiles, layout.tiles);
    if g.largest == 0 {
        card.discard().await?;
        return Err(Error::Unusable);
    }

    // Age of the data. It is only shown, so do without if it is not found.
    let metadata = source.load(client, from.metadata, from.packing, &mut m.scratch, &mut m.source).await;
    match metadata {
        Ok(u) => layout.header.data_time = data_time(&m.source[..u.len]),
        Err(e) if e.passes() => return Err(e),
        Err(_) => {}
    }

    // Names, out of the tiles on the card.
    let (words, seen) = m.list.split_at_mut(32 * 1024);
    let mut names = Names::new(&mut m.source, words, seen);
    let deepest = layout.header.levels.iter().flatten().last().copied().unwrap_or_default();
    let wanted: [fn(Kind) -> bool; 3] = [
        |k| (Kind::City..=Kind::Green).contains(&k),
        |k| (Kind::Path..=Kind::Motorway).contains(&k) || matches!(k, Kind::River | Kind::Stream),
        |k| k > Kind::Green || k == Kind::Rail,
    ];
    for want in wanted {
        for (_, l, x, y) in layout.all().filter(|a| a.1.zoom == deepest.zoom) {
            let mut entry = [0; 8];
            let Some(at) = l.entry(x, y) else { continue };
            card.read(at.into(), &mut entry).await?;
            let (at, len) = layout.header.tile(&entry).map_err(|_| Error::Damaged)?;
            let t = &mut m.tile[..len];
            card.read(at.into(), t).await?;
            names.take(t, l.zoom, x, y, want);
        }
    }
    let unsearchable = names.left_out;
    while names.sort_some() {
        breathe().await;
    }
    let (records, words) = names.finish();
    let base = layout.header.tiles + g.end;
    card.write(base.into(), records).await?;
    layout.header.names = base + records.len() as u32;
    layout.header.name_count = words.len() as u32;
    let mut at = u64::from(layout.header.names);
    for some in words.chunks(64) {
        let mut b = [0; 256];
        b.as_chunks_mut::<4>().0.iter_mut().zip(some).for_each(|(b, w)| b.copy_from_slice(&(base + w).to_le_bytes()));
        card.write(at, &b[..4 * some.len()]).await?;
        at += 4 * some.len() as u64;
    }
    layout.header.largest = g.largest;
    card.flush().await?;
    card.write(0, &layout.header.encode().map_err(|_| Error::Damaged)?).await?;
    card.flush().await?;
    card.finish().await?;
    Ok(Picked { tiles: layout.tiles as u32, damaged: g.damaged, unsearchable })
}

/// As [`scan`] for a leaf: it speaks only for its own part of the numbers, so
/// what comes after its last entry is left to the directory above.
fn scan_leaf(
    directory: &[u8],
    from: &pmtiles::Header,
    want: &[u64],
    plan: &mut [u64],
    n: usize,
) -> Result<(usize, Option<Span>), Error> {
    let last = entries(directory).last().map_or(0, |e| e.id.saturating_add(e.run.max(1)));
    let end = want.partition_point(|w| w >> INDEX_BITS < last);
    scan(directory, from.tiles, &want[..end.max(n)], plan, n)
}

/// Age of the data from the metadata, which is JSON; 0 if it does not say.
fn data_time(metadata: &[u8]) -> u32 {
    const KEY: &[u8] = b"osmosisreplicationtime\"";
    let find = |b: &[u8]| b.windows(KEY.len()).position(|w| w == KEY).map(|i| i + KEY.len());
    let rest = find(metadata).and_then(|i| metadata.get(i..));
    let value = rest.and_then(|r| r.splitn(3, |b| *b == b'"').nth(1));
    value.and_then(|v| core::str::from_utf8(v).ok()).and_then(parse_time).unwrap_or(0)
}
