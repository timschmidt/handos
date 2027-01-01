//! QR codes after ISO/IEC 18004: text for a phone, from any bytes.
//!
//! Only what a screen of 240 by 320 dots can show: versions 1 to 20, at most
//! [`MAX_BYTES`] bytes, always in byte mode. The code has the smallest size that
//! holds the text, and the better protection (M instead of L) where that costs no
//! larger one. Kanji, numbers on their own, several codes in a row and reading are
//! not there.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

/// Squares along each side of the largest code.
pub const MAX_SIDE: usize = 97;
/// The longest text, in bytes.
pub const MAX_BYTES: usize = 858;

const VERSIONS: u8 = 20;
const MAX_WORDS: usize = 1085;
const MAX_CHECK: usize = 30;

/// One bit for each square, rows from the top; bit 0 is at the left.
type Bits = [[u8; 13]; MAX_SIDE];

/// Bytes of memory that a code lies in.
pub const ROOM: usize = 1 + 13 * MAX_SIDE;

/// A finished code.
#[derive(Clone, Copy)]
pub struct Code<'a> {
    side: u8,
    rows: &'a Bits,
}

impl<'a> Code<'a> {
    /// The one that [`encode`] has left in this memory. Anything else in it gives
    /// a picture that means nothing.
    #[must_use]
    pub fn again(from: &'a [u8]) -> Option<Self> {
        let (side, rows) = from.split_first()?;
        Some(Self { side: *side, rows: rows.as_chunks::<13>().0.first_chunk()? })
    }

    /// Squares along each side, 21 to [`MAX_SIDE`]. Around it should be a white
    /// margin, four squares wide.
    #[must_use]
    pub fn side(&self) -> usize {
        self.side.into()
    }

    /// Whether a square is black. What is outside is white.
    #[must_use]
    pub fn is_black(&self, x: usize, y: usize) -> bool {
        get(self.rows, x, y)
    }
}

/// Bytes of memory that [`encode`] needs for the work.
pub const WORK: usize = MAX_WORDS + 13 * MAX_SIDE;

fn get(b: &Bits, x: usize, y: usize) -> bool {
    b.get(y).and_then(|r| r.get(x / 8)).is_some_and(|w| w >> (x % 8) & 1 != 0)
}

fn put(b: &mut Bits, x: usize, y: usize, on: bool) {
    if let Some(w) = b.get_mut(y).and_then(|r| r.get_mut(x / 8)) {
        *w = *w & !(1 << (x % 8)) | u8::from(on) << (x % 8);
    }
}

/// How well a code is protected: L mends 7 % of it, M 15 %.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Level {
    L,
    M,
}

/// For each version: check words in a block, and blocks.
const BLOCKS: [[(u8, u8); VERSIONS as usize]; 2] = [
    [
        (7, 1),
        (10, 1),
        (15, 1),
        (20, 1),
        (26, 1),
        (18, 2),
        (20, 2),
        (24, 2),
        (30, 2),
        (18, 4),
        (20, 4),
        (24, 4),
        (26, 4),
        (30, 4),
        (22, 6),
        (24, 6),
        (28, 6),
        (30, 6),
        (28, 7),
        (28, 8),
    ],
    [
        (10, 1),
        (16, 1),
        (26, 1),
        (18, 2),
        (24, 2),
        (16, 4),
        (18, 4),
        (22, 4),
        (22, 5),
        (26, 5),
        (30, 5),
        (22, 8),
        (22, 9),
        (24, 9),
        (24, 10),
        (28, 10),
        (28, 11),
        (26, 13),
        (26, 14),
        (26, 16),
    ],
];

/// A version at a level.
#[derive(Clone, Copy)]
struct Form {
    version: u8,
    level: Level,
}

impl Form {
    fn side(self) -> usize {
        17 + 4 * usize::from(self.version)
    }

    /// Words of data and checks together.
    fn words(self) -> usize {
        let v = usize::from(self.version);
        let mut squares = (16 * v + 128) * v + 64;
        if v >= 2 {
            let n = v / 7 + 2;
            squares -= (25 * n - 10) * n - 55;
        }
        if v >= 7 {
            squares -= 36;
        }
        squares / 8
    }

    /// Check words in a block, and blocks.
    fn blocks(self) -> (usize, usize) {
        let of = BLOCKS[self.level as usize];
        let (check, blocks) = of[usize::from(self.version.clamp(1, VERSIONS) - 1)];
        (check.into(), blocks.into())
    }

    fn data_words(self) -> usize {
        let (check, blocks) = self.blocks();
        self.words() - check * blocks
    }

    /// Bits for the length of the text.
    fn length_bits(self) -> usize {
        if self.version < 10 { 8 } else { 16 }
    }

    fn fits(self, bytes: usize) -> bool {
        4 + self.length_bits() + 8 * bytes <= 8 * self.data_words()
    }

    /// Where the small squares are, along each side. Zeros are unused.
    fn small_squares(self) -> [usize; 5] {
        let mut at = [0; 5];
        if self.version >= 2 {
            let n = usize::from(self.version) / 7 + 2;
            let step = (usize::from(self.version) * 4 + n * 2 + 1) / (n * 2 - 2) * 2;
            at[0] = 6;
            for (i, a) in at.iter_mut().enumerate().take(n).skip(1) {
                *a = self.side() - 7 - (n - 1 - i) * step;
            }
        }
        at
    }
}

/// Multiplies in the field of 256 numbers that the checks count in.
fn times(a: u8, b: u8) -> u8 {
    let mut z = 0u8;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x1d);
        z ^= (b >> i & 1) * a;
    }
    z
}

/// The divisor for so many check words, without its first number, which is 1.
fn divisor(check: usize) -> [u8; MAX_CHECK] {
    let mut d = [0; MAX_CHECK];
    let used = check.clamp(1, MAX_CHECK);
    d[used - 1] = 1;
    let mut root = 1;
    for _ in 0..used {
        for j in 0..used {
            d[j] = times(d[j], root) ^ if j + 1 < used { d[j + 1] } else { 0 };
        }
        root = times(root, 2);
    }
    d
}

/// The check words of a block.
fn checks(block: impl Iterator<Item = u8>, divisor: &[u8]) -> [u8; MAX_CHECK] {
    let mut rest = [0; MAX_CHECK];
    let n = divisor.len().clamp(1, MAX_CHECK);
    for b in block {
        let by = b ^ rest[0];
        rest.copy_within(1..n, 0);
        rest[n - 1] = 0;
        for (r, d) in rest.iter_mut().zip(divisor) {
            *r ^= times(*d, by);
        }
    }
    rest
}

/// Writes bits one after the other.
struct Writer<'a> {
    to: &'a mut [u8],
    at: usize,
}

impl Writer<'_> {
    fn bits(&mut self, value: u32, n: usize) {
        for i in (0..n).rev() {
            if let Some(b) = self.to.get_mut(self.at / 8) {
                *b |= ((value >> i & 1) as u8) << (7 - self.at % 8);
            }
            self.at += 1;
        }
    }
}

/// Makes a code of `bytes`. `None` if they are too many, `work` is shorter than
/// [`WORK`], or `out` than [`ROOM`]. Nothing in `work` matters afterwards, but it
/// holds what was encoded.
pub fn encode<'a>(bytes: &[u8], work: &mut [u8], out: &'a mut [u8]) -> Option<Code<'a>> {
    let (words, rest) = work.split_at_mut_checked(MAX_WORDS)?;
    let fixed = rest.as_chunks_mut::<13>().0.first_chunk_mut::<MAX_SIDE>()?;
    let (side, rows) = out.split_first_mut()?;
    let rows = rows.as_chunks_mut::<13>().0.first_chunk_mut::<MAX_SIDE>()?;
    let mut form = (1..=VERSIONS).map(|version| Form { version, level: Level::L }).find(|f| f.fits(bytes.len()))?;
    let better = Form { level: Level::M, ..form };
    if better.fits(bytes.len()) {
        form = better;
    }
    let data = form.data_words();
    words.fill(0);
    let mut w = Writer { to: &mut words[..data], at: 0 };
    w.bits(0b0100, 4);
    w.bits(bytes.len() as u32, form.length_bits());
    for b in bytes {
        w.bits((*b).into(), 8);
    }
    // The end and the rest of its byte are zeros, and then two bytes in turn.
    let full = (w.at + 4).div_ceil(8).min(data);
    for (i, b) in words[full..data].iter_mut().enumerate() {
        *b = if i % 2 == 0 { 0xec } else { 0x11 };
    }
    *side = form.side() as u8;
    rows.fill([0; 13]);
    fixed.fill([0; 13]);
    draw_fixed(form, rows, fixed);
    draw_data(form, words, rows, fixed);
    let mut best = (u32::MAX, 0);
    for mask in 0..8 {
        turn(mask, form, rows, fixed);
        draw_format(form, mask, rows, fixed);
        best = best.min((ugliness(rows, form.side()), mask));
        turn(mask, form, rows, fixed);
    }
    turn(best.1, form, rows, fixed);
    draw_format(form, best.1, rows, fixed);
    Some(Code { side: *side, rows })
}

/// The signs by which a reader finds and straightens the code.
fn draw_fixed(form: Form, rows: &mut Bits, fixed: &mut Bits) {
    let side = form.side();
    let mut set = |x: usize, y: usize, on: bool| {
        put(rows, x, y, on);
        put(fixed, x, y, true);
    };
    for i in 0..side {
        set(6, i, i % 2 == 0);
        set(i, 6, i % 2 == 0);
    }
    // The three large squares, each with its margin.
    for (cx, cy) in [(3, 3), (side - 4, 3), (3, side - 4)] {
        for y in (cy + 4).saturating_sub(8)..=cy + 4 {
            for x in (cx + 4).saturating_sub(8)..=cx + 4 {
                let far = x.abs_diff(cx).max(y.abs_diff(cy));
                if x < side && y < side {
                    set(x, y, far != 2 && far != 4);
                }
            }
        }
    }
    let at = form.small_squares();
    let last = at.iter().max().copied().unwrap_or(0);
    for cy in at.into_iter().filter(|a| *a != 0) {
        for cx in at.into_iter().filter(|a| *a != 0) {
            // There is a large one already.
            if (cx, cy) == (6, 6) || (cx, cy) == (6, last) || (cx, cy) == (last, 6) {
                continue;
            }
            for y in cy - 2..=cy + 2 {
                for x in cx - 2..=cx + 2 {
                    set(x, y, x.abs_diff(cx).max(y.abs_diff(cy)) != 1);
                }
            }
        }
    }
    if form.version >= 7 {
        let bits = version_bits(form.version);
        for i in 0..18 {
            let (a, b, on) = (side - 11 + i % 3, i / 3, bits >> i & 1 != 0);
            set(a, b, on);
            set(b, a, on);
        }
    }
    draw_format(form, 0, rows, fixed);
}

/// The version with its checks.
fn version_bits(version: u8) -> u32 {
    let mut rest = u32::from(version);
    for _ in 0..12 {
        rest = (rest << 1) ^ ((rest >> 11) * 0x1f25);
    }
    u32::from(version) << 12 | rest
}

/// Level and mask with their checks.
fn format_bits(level: Level, mask: u8) -> u32 {
    let data = if level == Level::L { 8 } else { 0 } | u32::from(mask);
    let mut rest = data;
    for _ in 0..10 {
        rest = (rest << 1) ^ ((rest >> 9) * 0x537);
    }
    (data << 10 | rest) ^ 0x5412
}

/// Twice, so that one of them may be lost.
fn draw_format(form: Form, mask: u8, rows: &mut Bits, fixed: &mut Bits) {
    let (bits, side) = (format_bits(form.level, mask), form.side());
    let mut set = |x: usize, y: usize, on: bool| {
        put(rows, x, y, on);
        put(fixed, x, y, true);
    };
    for i in 0..15 {
        let on = bits >> i & 1 != 0;
        match i {
            0..=5 => set(8, i, on),
            6 | 7 => set(8, i + 1, on),
            8 => set(7, 8, on),
            _ => set(14 - i, 8, on),
        }
        if i < 8 { set(side - 1 - i, 8, on) } else { set(8, side - 15 + i, on) }
    }
    set(8, side - 8, true);
}

/// The words, one of each block in turn, along columns that go up and down.
fn draw_data(form: Form, data: &[u8], rows: &mut Bits, fixed: &Bits) {
    let (check, blocks) = form.blocks();
    let all = form.data_words();
    // The last blocks may have one word more.
    let (short, short_ones) = (all / blocks, blocks - all % blocks);
    let start = |b: usize| b * short + b.saturating_sub(short_ones);
    let length = |b: usize| short + usize::from(b >= short_ones);
    let by = divisor(check);
    let side = form.side();
    let mut squares = (0..side / 2).flat_map(move |i| {
        // From the right; the column with the dotted line is left out.
        let pair = side - 1 - 2 * i;
        let right = if pair <= 6 { pair - 1 } else { pair };
        (0..side).flat_map(move |n| {
            let y = if i % 2 == 0 { side - 1 - n } else { n };
            [(right, y), (right - 1, y)]
        })
    });
    let mut word = |w: u8| {
        for i in (0..8).rev() {
            let Some((x, y)) = squares.by_ref().find(|(x, y)| !get(fixed, *x, *y)) else { return };
            put(rows, x, y, w >> i & 1 != 0);
        }
    };
    for i in 0..=short {
        for b in (0..blocks).filter(|b| i < length(*b)) {
            word(data.get(start(b) + i).copied().unwrap_or(0));
        }
    }
    for i in 0..check {
        for b in 0..blocks {
            let block = data.iter().skip(start(b)).take(length(b)).copied();
            word(checks(block, &by[..check])[i]);
        }
    }
}

/// Turns the squares of a mask round; twice is as before.
fn turn(mask: u8, form: Form, rows: &mut Bits, fixed: &Bits) {
    for y in 0..form.side() {
        for x in 0..form.side() {
            let hit = match mask {
                0 => (x + y) % 2,
                1 => y % 2,
                2 => x % 3,
                3 => (x + y) % 3,
                4 => (x / 3 + y / 2) % 2,
                5 => x * y % 2 + x * y % 3,
                6 => (x * y % 2 + x * y % 3) % 2,
                _ => ((x + y) % 2 + x * y % 3) % 2,
            };
            if hit == 0 && !get(fixed, x, y) {
                let was = get(rows, x, y);
                put(rows, x, y, !was);
            }
        }
    }
}

/// What makes a code hard to read: long lines and blocks of one colour, what
/// looks like a large square, and much more of one colour than of the other.
fn ugliness(rows: &Bits, side: usize) -> u32 {
    let mut sum = 0;
    for down in [false, true] {
        for a in 0..side {
            let at = |b: usize| if down { get(rows, a, b) } else { get(rows, b, a) };
            let (mut run, mut last, mut seen) = (0u32, false, 0u32);
            for b in 0..side {
                let on = at(b);
                run = if b > 0 && on == last { run + 1 } else { 1 };
                last = on;
                sum += match run {
                    5 => 3,
                    6.. => 1,
                    _ => 0,
                };
                seen = (seen << 1 | u32::from(on)) & 0x7ff;
                // 1011101 with four white ones before or behind it.
                if b >= 10 && (seen == 0b101_1101_0000 || seen == 0b000_0101_1101) {
                    sum += 40;
                }
            }
        }
    }
    let mut black = 0;
    for y in 0..side {
        for x in 0..side {
            let on = get(rows, x, y);
            black += usize::from(on);
            let same = |dx: usize, dy: usize| get(rows, x + dx, y + dy) == on;
            if x + 1 < side && y + 1 < side && same(1, 0) && same(0, 1) && same(1, 1) {
                sum += 3;
            }
        }
    }
    let all = side * side;
    // Ten for each twentieth away from a half.
    sum + 10 * ((black * 20).abs_diff(all * 10) / all) as u32
}

#[cfg(test)]
mod tests;
