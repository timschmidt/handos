//! Image buffers in the controller's native pixel order.
//!
//! The panel has 240 source columns and 320 gate rows. Pixels are stored
//! row-major in the controller's byte order (8 pixels per byte, leftmost in
//! the most significant bit) and accessed as little-endian 32-bit words, so
//! a word is exactly four controller bytes: pixel `i = y * 240 + x` is bit
//! `8 * (i / 8 % 4) + 7 - i % 8` of word `i / 32`. Two rows
//! (480 pixels) are exactly 15 words, so the drive scheduler works on
//! *row pairs*.
//!
//! [`Frame`] is a 1-bit image (set bit = white). [`GrayFrame`] is a 2-bit
//! image with four levels (0 = black … 3 = white). Both remember which row
//! pairs changed since the display last looked at them, support a
//! [`Rotation`] for drawing, and implement `embedded-graphics`'
//! `DrawTarget` with the `graphics` feature.

use crate::engine::{Engine, Plane, Refresh};

/// Native width (source channels).
pub const WIDTH: usize = 240;
/// Native height (gate lines).
pub const HEIGHT: usize = 320;
/// Bytes per native row in the controller's RAM format.
pub const ROW_BYTES: usize = WIDTH / 8;
/// Bytes per full 1-bit frame in the controller's RAM format.
pub const FRAME_BYTES: usize = ROW_BYTES * HEIGHT;
/// Pixels per frame.
pub const PIXELS: usize = WIDTH * HEIGHT;
/// 32-pixel words per frame.
pub const WORDS: usize = PIXELS / 32;
/// Row pairs per frame.
pub const PAIRS: usize = HEIGHT / 2;
/// Words per row pair.
pub const PAIR_WORDS: usize = 2 * WIDTH / 32;

/// A set of row pairs (one bit per pair).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PairSet([u32; PAIRS.div_ceil(32)]);

// `len` and `iter` rely on it.
const _: () = assert!(PAIRS.is_multiple_of(32));

impl PairSet {
    /// No pairs.
    pub const EMPTY: PairSet = PairSet([0; PAIRS.div_ceil(32)]);
    /// Every pair.
    pub const ALL: PairSet = PairSet([u32::MAX; PAIRS.div_ceil(32)]);

    /// Add pair `p`.
    #[inline]
    pub fn insert(&mut self, p: usize) {
        self.0[p / 32] |= 1 << (p % 32);
    }

    /// Remove pair `p`.
    #[inline]
    pub fn remove(&mut self, p: usize) {
        self.0[p / 32] &= !(1 << (p % 32));
    }

    /// Set or clear pair `p`.
    #[inline]
    pub fn set(&mut self, p: usize, on: bool) {
        if on { self.insert(p) } else { self.remove(p) }
    }

    /// True if `p` is in the set.
    #[inline]
    pub fn contains(&self, p: usize) -> bool {
        self.0[p / 32] & (1 << (p % 32)) != 0
    }

    /// Add every pair of `other`.
    #[inline]
    pub fn union(&mut self, other: &PairSet) {
        for (a, b) in self.0.iter_mut().zip(other.0.iter()) {
            *a |= b;
        }
    }

    /// Keep only the pairs also in `other`.
    #[inline]
    pub fn intersect(&mut self, other: &PairSet) {
        for (a, b) in self.0.iter_mut().zip(other.0.iter()) {
            *a &= b;
        }
    }

    /// Remove every pair of `other`.
    #[inline]
    pub fn subtract(&mut self, other: &PairSet) {
        for (a, b) in self.0.iter_mut().zip(other.0.iter()) {
            *a &= !b;
        }
    }

    /// Add the pairs covering rows `first..=last`.
    pub fn insert_rows(&mut self, first: usize, last: usize) {
        for p in first / 2..=(last / 2).min(PAIRS - 1) {
            self.insert(p);
        }
    }

    /// True if no pair is set.
    pub fn is_empty(&self) -> bool {
        self.first().is_none()
    }

    /// Lowest pair in the set.
    pub fn first(&self) -> Option<usize> {
        for (i, &w) in self.0.iter().enumerate() {
            if w != 0 {
                let p = i * 32 + w.trailing_zeros() as usize;
                return (p < PAIRS).then_some(p);
            }
        }
        None
    }

    /// Highest pair in the set.
    pub fn last(&self) -> Option<usize> {
        for (i, &w) in self.0.iter().enumerate().rev() {
            let w = if i == self.0.len() - 1 { w & (u32::MAX >> (32 * self.0.len() - PAIRS)) } else { w };
            if w != 0 {
                return Some(i * 32 + 31 - w.leading_zeros() as usize);
            }
        }
        None
    }

    /// Number of pairs in the set.
    pub fn len(&self) -> usize {
        // PAIRS fills the words exactly: no stray bits to mask.
        self.0.iter().map(|w| w.count_ones() as usize).sum()
    }

    /// The pairs in the set, in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(i, &w)| {
            let mut w = w;
            core::iter::from_fn(move || {
                if w == 0 {
                    return None;
                }
                let b = w.trailing_zeros() as usize;
                w &= w - 1;
                Some(i * 32 + b)
            })
        })
    }
}

/// Drawing orientation. The native orientation is portrait (240 × 320,
/// flex cable at the bottom of the T-Deck Pro).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Rotation {
    /// Native portrait, 240 × 320.
    #[default]
    Deg0,
    /// Landscape, 320 × 240, rotated 90° clockwise.
    Deg90,
    /// Portrait upside down.
    Deg180,
    /// Landscape, rotated 270° clockwise.
    Deg270,
}

impl Rotation {
    /// Logical (width, height) when drawing in this orientation.
    pub const fn size(self) -> (usize, usize) {
        match self {
            Rotation::Deg0 | Rotation::Deg180 => (WIDTH, HEIGHT),
            Rotation::Deg90 | Rotation::Deg270 => (HEIGHT, WIDTH),
        }
    }

    /// Map logical coordinates to native ones (None when out of range).
    #[inline]
    pub fn to_native(self, x: i32, y: i32) -> Option<(usize, usize)> {
        let (w, h) = self.size();
        if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
            return None;
        }
        let (x, y) = (x as usize, y as usize);
        Some(match self {
            Rotation::Deg0 => (x, y),
            Rotation::Deg90 => (WIDTH - 1 - y, x),
            Rotation::Deg180 => (WIDTH - 1 - x, HEIGHT - 1 - y),
            Rotation::Deg270 => (y, HEIGHT - 1 - x),
        })
    }

    /// Native bounding box (x0, y0, x1, y1), exclusive ends, of a clipped
    /// logical rectangle.
    fn native_rect(self, x: i32, y: i32, w: i32, h: i32) -> Option<(usize, usize, usize, usize)> {
        let (lw, lh) = self.size();
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x.saturating_add(w)).min(lw as i32);
        let y1 = (y.saturating_add(h)).min(lh as i32);
        if x0 >= x1 || y0 >= y1 {
            return None;
        }
        let (ax, ay) = self.to_native(x0, y0)?;
        let (bx, by) = self.to_native(x1 - 1, y1 - 1)?;
        Some((ax.min(bx), ay.min(by), ax.max(bx) + 1, ay.max(by) + 1))
    }
}

/// Word index and bit mask of native pixel `(x, y)`.
#[inline]
pub(crate) fn bit(x: usize, y: usize) -> (usize, u32) {
    let i = y * WIDTH + x;
    (i / 32, 1u32 << (8 * (i / 8 % 4) + 7 - i % 8))
}

/// Set (`on`) or clear the native span `[x0, x1)` of row `y` in `plane`.
/// Returns true if any bit changed.
#[inline]
fn fill_span(plane: &mut [u32; WORDS], y: usize, x0: usize, x1: usize, on: bool) -> bool {
    let (start, end) = (y * WIDTH + x0, y * WIDTH + x1);
    let mut changed = 0u32;
    let mut k = start / 8;
    while k * 8 < end {
        // One word at a time: collect the masks of its bytes in the span.
        let w = k / 4;
        let mut mask = 0u32;
        while k / 4 == w && k * 8 < end {
            let a = start.max(8 * k) - 8 * k;
            let b = end.min(8 * k + 8) - 8 * k;
            let byte = (0xffu32 >> a) & (0xffu32 << (8 - b)) & 0xff;
            mask |= byte << (8 * (k % 4));
            k += 1;
        }
        let old = plane[w];
        let new = if on { old | mask } else { old & !mask };
        changed |= old ^ new;
        plane[w] = new;
    }
    changed != 0
}

/// Fill every row pair of `planes` with the matching value, recording the
/// pairs whose content changed.
fn fill_planes(planes: &mut [&mut [u32; WORDS]], values: &[u32], changes: &mut PairSet) {
    for p in 0..PAIRS {
        let r = p * PAIR_WORDS..(p + 1) * PAIR_WORDS;
        let mut changed = false;
        for (plane, &v) in planes.iter_mut().zip(values) {
            for w in &mut plane[r.clone()] {
                changed |= *w != v;
                *w = v;
            }
        }
        if changed {
            changes.insert(p);
        }
    }
}

/// Byte `k` of a plane in the controller's RAM format.
#[inline]
fn plane_byte(plane: &[u32; WORDS], k: usize) -> u8 {
    (plane[k / 4] >> (8 * (k % 4))) as u8
}

/// A target image the display can show.
pub trait Image {
    /// Target levels of the 32 pixels of word `w` as two bit-planes
    /// `(hi, lo)`: level `2 * hi + lo`, 3 = white, 0 = black.
    fn levels(&self, w: usize) -> (u32, u32);

    /// Row pairs changed since [`clear_changes`](Self::clear_changes).
    fn changes(&self) -> PairSet;

    /// Forget the recorded changes (the display has looked at them).
    fn clear_changes(&mut self);

    /// Mark every row pair changed (to have the display re-examine all).
    fn mark_all_changed(&mut self);

    /// True if any change is recorded.
    fn has_changes(&self) -> bool {
        !self.changes().is_empty()
    }

    /// True if the image may contain the two intermediate gray levels.
    fn has_gray(&self) -> bool;

    /// Row pairs that may hold gray pixels (where `hi` and `lo` of
    /// [`levels`](Self::levels) differ); a superset is fine. The engine
    /// checks only these pairs for gray when they change. Default: every
    /// pair if [`has_gray`](Self::has_gray), none otherwise.
    fn gray_pairs(&self) -> PairSet {
        if self.has_gray() { PairSet::ALL } else { PairSet::EMPTY }
    }

    /// The two bit-planes `(hi, lo)` of [`levels`](Self::levels) for the
    /// whole image ([`Frame`]: its bits twice). Where `hi` equals `lo` the
    /// pixels are black or white, and the engine runs row pairs without gray
    /// pixels through its 1-bit kernels with `hi` alone.
    fn planes(&self) -> (&[u32; WORDS], &[u32; WORDS]);

    /// Byte `k` of a 1-bit rendering in the controller's RAM format, for
    /// factory (OTP) refreshes. Gray levels 2 and 3 count as white.
    fn mono_byte(&self, k: usize) -> u8;

    /// [`Engine::begin`] for this image. The images of this crate override
    /// this and the next two with the same body: their kernels are then
    /// compiled here, at this crate's optimisation level, and not at that of
    /// whoever calls [`FastDisplay::show`](crate::FastDisplay::show).
    #[doc(hidden)]
    fn begin_on(&mut self, engine: &mut Engine) -> Option<Refresh>
    where
        Self: Sized,
    {
        engine.begin(self)
    }

    /// [`Engine::encode_reversed`] for this image.
    #[doc(hidden)]
    fn encode_on(&self, engine: &mut Engine, plane: Plane, first: usize, out: &mut [u32])
    where
        Self: Sized,
    {
        engine.encode_reversed(self, plane, first, out)
    }

    /// [`Engine::commit`] for this image.
    #[doc(hidden)]
    fn commit_on(&self, engine: &mut Engine) -> u32
    where
        Self: Sized,
    {
        engine.commit(self)
    }
}

/// See [`Image::begin_on`].
macro_rules! compiled_here {
    () => {
        fn begin_on(&mut self, engine: &mut Engine) -> Option<Refresh> {
            engine.begin(self)
        }
        fn encode_on(&self, engine: &mut Engine, plane: Plane, first: usize, out: &mut [u32]) {
            engine.encode_reversed(self, plane, first, out)
        }
        fn commit_on(&self, engine: &mut Engine) -> u32 {
            engine.commit(self)
        }
    };
}

/// A 1-bit image. Set bits are white.
#[derive(Clone)]
pub struct Frame {
    bits: [u32; WORDS],
    changes: PairSet,
    rotation: Rotation,
}

impl Default for Frame {
    fn default() -> Self {
        Self::white()
    }
}

impl Frame {
    /// All-white frame (every pair marked changed).
    pub const fn white() -> Self {
        Self { bits: [u32::MAX; WORDS], changes: PairSet::ALL, rotation: Rotation::Deg0 }
    }

    /// All-black frame (every pair marked changed).
    pub const fn black() -> Self {
        Self { bits: [0; WORDS], changes: PairSet::ALL, rotation: Rotation::Deg0 }
    }

    /// All zeros: a `static` of it takes no room in the program's image.
    /// It is black, but marks nothing as changed: after
    /// [`clear(false)`](Self::clear) it is what [`white`](Self::white) gives.
    pub const fn blank() -> Self {
        Self { bits: [0; WORDS], changes: PairSet::EMPTY, rotation: Rotation::Deg0 }
    }

    /// Drawing orientation.
    pub fn rotation(&self) -> Rotation {
        self.rotation
    }

    /// Set the drawing orientation. Existing content is not moved.
    pub fn set_rotation(&mut self, rotation: Rotation) {
        self.rotation = rotation;
    }

    /// Logical (width, height) in the current orientation.
    pub fn size(&self) -> (usize, usize) {
        self.rotation.size()
    }

    /// Native words (set bit = white).
    pub fn words(&self) -> &[u32; WORDS] {
        &self.bits
    }

    /// Mutable native words. Marks every pair changed.
    pub fn words_mut(&mut self) -> &mut [u32; WORDS] {
        self.changes = PairSet::ALL;
        &mut self.bits
    }

    /// Fill with one color (recording only the pairs that change).
    pub fn clear(&mut self, black: bool) {
        let v = if black { 0 } else { u32::MAX };
        fill_planes(&mut [&mut self.bits], &[v], &mut self.changes);
    }

    /// Set a pixel (logical coordinates); out-of-range pixels are ignored.
    #[inline]
    pub fn set(&mut self, x: i32, y: i32, black: bool) {
        if let Some((nx, ny)) = self.rotation.to_native(x, y) {
            let (w, m) = bit(nx, ny);
            let old = self.bits[w];
            let new = if black { old & !m } else { old | m };
            if new != old {
                self.bits[w] = new;
                self.changes.insert(ny / 2);
            }
        }
    }

    /// True if the pixel is black. Out-of-range reads are white.
    #[inline]
    pub fn get(&self, x: i32, y: i32) -> bool {
        match self.rotation.to_native(x, y) {
            Some((nx, ny)) => {
                let (w, m) = bit(nx, ny);
                self.bits[w] & m == 0
            }
            None => false,
        }
    }

    /// Fill a clipped rectangle (logical coordinates).
    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, black: bool) {
        if let Some((x0, y0, x1, y1)) = self.rotation.native_rect(x, y, w, h) {
            for ny in y0..y1 {
                if fill_span(&mut self.bits, ny, x0, x1, !black) {
                    self.changes.insert(ny / 2);
                }
            }
        }
    }

    /// Copy another frame's pixels (marking only pairs that differ).
    pub fn copy_from(&mut self, other: &Frame) {
        for p in 0..PAIRS {
            let r = p * PAIR_WORDS..(p + 1) * PAIR_WORDS;
            if self.bits[r.clone()] != other.bits[r.clone()] {
                self.bits[r.clone()].copy_from_slice(&other.bits[r]);
                self.changes.insert(p);
            }
        }
    }
}

impl Image for Frame {
    compiled_here!();

    #[inline]
    fn levels(&self, w: usize) -> (u32, u32) {
        (self.bits[w], self.bits[w])
    }

    fn changes(&self) -> PairSet {
        self.changes
    }

    fn clear_changes(&mut self) {
        self.changes = PairSet::EMPTY;
    }

    fn mark_all_changed(&mut self) {
        self.changes = PairSet::ALL;
    }

    fn has_gray(&self) -> bool {
        false
    }

    #[inline]
    fn planes(&self) -> (&[u32; WORDS], &[u32; WORDS]) {
        (&self.bits, &self.bits)
    }

    #[inline]
    fn mono_byte(&self, k: usize) -> u8 {
        plane_byte(&self.bits, k)
    }
}

/// A 1-bit view of an image's high plane ([`Image::planes`]). The engine runs every
/// 1-bit row pair through it, so that its 1-bit kernels exist once for all
/// image types.
#[derive(Clone, Copy)]
pub(crate) struct Mono<'a>(pub(crate) &'a [u32; WORDS]);

impl Image for Mono<'_> {
    #[inline]
    fn levels(&self, w: usize) -> (u32, u32) {
        (self.0[w], self.0[w])
    }

    fn changes(&self) -> PairSet {
        PairSet::EMPTY
    }

    fn clear_changes(&mut self) {}

    fn mark_all_changed(&mut self) {}

    fn has_gray(&self) -> bool {
        false
    }

    #[inline]
    fn planes(&self) -> (&[u32; WORDS], &[u32; WORDS]) {
        (self.0, self.0)
    }

    #[inline]
    fn mono_byte(&self, k: usize) -> u8 {
        plane_byte(self.0, k)
    }
}

/// A 2-bit image with four levels: 0 black, 1 dark gray, 2 light gray,
/// 3 white. Stored as two bit-planes (38,400 bytes).
#[derive(Clone)]
pub struct GrayFrame {
    hi: [u32; WORDS],
    lo: [u32; WORDS],
    changes: PairSet,
    /// Pairs that may hold gray pixels: set by gray writes, cleared when a
    /// pair is filled with black or white entirely.
    gray: PairSet,
    rotation: Rotation,
}

impl Default for GrayFrame {
    fn default() -> Self {
        Self::white()
    }
}

impl GrayFrame {
    /// All-white image (every pair marked changed).
    pub const fn white() -> Self {
        Self {
            hi: [u32::MAX; WORDS],
            lo: [u32::MAX; WORDS],
            changes: PairSet::ALL,
            gray: PairSet::EMPTY,
            rotation: Rotation::Deg0,
        }
    }

    /// Drawing orientation.
    pub fn rotation(&self) -> Rotation {
        self.rotation
    }

    /// Set the drawing orientation. Existing content is not moved.
    pub fn set_rotation(&mut self, rotation: Rotation) {
        self.rotation = rotation;
    }

    /// Logical (width, height) in the current orientation.
    pub fn size(&self) -> (usize, usize) {
        self.rotation.size()
    }

    /// Fill with one level (0 black … 3 white).
    pub fn clear(&mut self, level: u8) {
        let hi = if level & 2 != 0 { u32::MAX } else { 0 };
        let lo = if level & 1 != 0 { u32::MAX } else { 0 };
        fill_planes(&mut [&mut self.hi, &mut self.lo], &[hi, lo], &mut self.changes);
        self.gray = if hi != lo { PairSet::ALL } else { PairSet::EMPTY };
    }

    /// Set a pixel to `level` (0 black … 3 white); out-of-range ignored.
    #[inline]
    pub fn set(&mut self, x: i32, y: i32, level: u8) {
        if let Some((nx, ny)) = self.rotation.to_native(x, y) {
            let (w, m) = bit(nx, ny);
            let (h0, l0) = (self.hi[w], self.lo[w]);
            let h = if level & 2 != 0 { h0 | m } else { h0 & !m };
            let l = if level & 1 != 0 { l0 | m } else { l0 & !m };
            if h != h0 || l != l0 {
                self.hi[w] = h;
                self.lo[w] = l;
                self.changes.insert(ny / 2);
                if h != l {
                    self.gray.insert(ny / 2);
                }
            }
        }
    }

    /// Level of a pixel (0 black … 3 white). Out-of-range reads are white.
    #[inline]
    pub fn get(&self, x: i32, y: i32) -> u8 {
        match self.rotation.to_native(x, y) {
            Some((nx, ny)) => {
                let (w, m) = bit(nx, ny);
                u8::from(self.hi[w] & m != 0) * 2 + u8::from(self.lo[w] & m != 0)
            }
            None => 3,
        }
    }

    /// Fill a clipped rectangle (logical coordinates) with `level`.
    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, level: u8) {
        if let Some((x0, y0, x1, y1)) = self.rotation.native_rect(x, y, w, h) {
            let gray = (level >> 1 ^ level) & 1 != 0;
            for ny in y0..y1 {
                let a = fill_span(&mut self.hi, ny, x0, x1, level & 2 != 0);
                let b = fill_span(&mut self.lo, ny, x0, x1, level & 1 != 0);
                if a || b {
                    self.changes.insert(ny / 2);
                }
                if gray {
                    self.gray.insert(ny / 2);
                } else if x0 == 0 && x1 == WIDTH && ny % 2 == 1 && ny > y0 {
                    // Both rows of the pair filled black or white.
                    self.gray.remove(ny / 2);
                }
            }
        }
    }
}

impl GrayFrame {
    /// Set the level planes of word `w` (engine use).
    pub(crate) fn set_levels(&mut self, w: usize, hi: u32, lo: u32) {
        self.hi[w] = hi;
        self.lo[w] = lo;
        if hi != lo {
            self.gray.insert(w / PAIR_WORDS);
        }
    }
}

impl Image for GrayFrame {
    compiled_here!();

    #[inline]
    fn levels(&self, w: usize) -> (u32, u32) {
        (self.hi[w], self.lo[w])
    }

    fn changes(&self) -> PairSet {
        self.changes
    }

    fn clear_changes(&mut self) {
        self.changes = PairSet::EMPTY;
    }

    fn mark_all_changed(&mut self) {
        self.changes = PairSet::ALL;
    }

    fn has_gray(&self) -> bool {
        true
    }

    fn gray_pairs(&self) -> PairSet {
        self.gray
    }

    #[inline]
    fn planes(&self) -> (&[u32; WORDS], &[u32; WORDS]) {
        (&self.hi, &self.lo)
    }

    #[inline]
    fn mono_byte(&self, k: usize) -> u8 {
        plane_byte(&self.hi, k)
    }
}

#[cfg(feature = "graphics")]
mod graphics {
    use super::{Frame, GrayFrame};
    use embedded_graphics_core::{
        Pixel,
        draw_target::DrawTarget,
        geometry::{OriginDimensions, Size},
        pixelcolor::{BinaryColor, Gray2, GrayColor},
        primitives::Rectangle,
    };

    impl OriginDimensions for Frame {
        fn size(&self) -> Size {
            let (w, h) = self.rotation.size();
            Size::new(w as u32, h as u32)
        }
    }

    /// `BinaryColor::On` draws black.
    impl DrawTarget for Frame {
        type Color = BinaryColor;
        type Error = core::convert::Infallible;

        fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
        where
            I: IntoIterator<Item = Pixel<Self::Color>>,
        {
            for Pixel(p, c) in pixels {
                self.set(p.x, p.y, c.is_on());
            }
            Ok(())
        }

        fn fill_solid(&mut self, area: &Rectangle, color: Self::Color) -> Result<(), Self::Error> {
            let s = area.size;
            self.fill_rect(area.top_left.x, area.top_left.y, s.width as i32, s.height as i32, color.is_on());
            Ok(())
        }

        fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
            Frame::clear(self, color.is_on());
            Ok(())
        }
    }

    impl OriginDimensions for GrayFrame {
        fn size(&self) -> Size {
            let (w, h) = self.rotation.size();
            Size::new(w as u32, h as u32)
        }
    }

    /// `Gray2` luma 0 is black, 3 is white.
    impl DrawTarget for GrayFrame {
        type Color = Gray2;
        type Error = core::convert::Infallible;

        fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
        where
            I: IntoIterator<Item = Pixel<Self::Color>>,
        {
            for Pixel(p, c) in pixels {
                self.set(p.x, p.y, c.luma());
            }
            Ok(())
        }

        fn fill_solid(&mut self, area: &Rectangle, color: Self::Color) -> Result<(), Self::Error> {
            let s = area.size;
            self.fill_rect(area.top_left.x, area.top_left.y, s.width as i32, s.height as i32, color.luma());
            Ok(())
        }

        fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
            GrayFrame::clear(self, color.luma());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cleared_blank_frame_is_a_white_one() {
        let (mut f, white) = (Frame::blank(), Frame::white());
        f.clear(false);
        assert!(f.words() == white.words() && f.rotation() == white.rotation());
        assert!((0..PAIRS).all(|p| f.changes().contains(p) && white.changes().contains(p)));
    }

    #[test]
    fn layout_and_bytes() {
        let mut f = Frame::white();
        f.clear_changes();
        f.set(0, 0, true);
        f.set(239, 1, true);
        assert_eq!(f.mono_byte(0), 0x7f);
        assert_eq!(f.mono_byte(2 * ROW_BYTES - 1), 0xfe);
        assert!(f.get(0, 0) && f.get(239, 1) && !f.get(1, 0));
        assert_eq!(f.changes().first(), Some(0));
        assert_eq!(f.changes().len(), 1);
    }

    #[test]
    fn fill_rect_matches_set() {
        for rot in [Rotation::Deg0, Rotation::Deg90, Rotation::Deg180, Rotation::Deg270] {
            let mut a = Frame::white();
            let mut b = Frame::white();
            a.set_rotation(rot);
            b.set_rotation(rot);
            a.fill_rect(5, 7, 37, 11, true);
            for y in 7..18 {
                for x in 5..42 {
                    b.set(x, y, true);
                }
            }
            assert!(a.words() == b.words(), "{rot:?}");
            assert_eq!(a.changes(), b.changes());
        }
    }

    #[test]
    fn rotation_maps_corners() {
        let r = Rotation::Deg90;
        assert_eq!(r.size(), (320, 240));
        assert_eq!(r.to_native(0, 0), Some((239, 0)));
        assert_eq!(r.to_native(319, 239), Some((0, 319)));
        assert_eq!(Rotation::Deg270.to_native(0, 0), Some((0, 319)));
        assert_eq!(Rotation::Deg180.to_native(0, 0), Some((239, 319)));
    }

    /// `gray_pairs` always covers every pair with a gray pixel, and drops
    /// pairs filled black or white entirely.
    #[test]
    fn gray_pairs_cover_gray_pixels() {
        let exact = |g: &GrayFrame| {
            let (hi, lo) = g.planes();
            let mut set = PairSet::EMPTY;
            for w in 0..WORDS {
                if hi[w] != lo[w] {
                    set.insert(w / PAIR_WORDS);
                }
            }
            set
        };
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |n: i32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as i32
        };
        let mut g = GrayFrame::white();
        assert!(g.gray_pairs().is_empty());
        for step in 0..3000 {
            g.set_rotation([Rotation::Deg0, Rotation::Deg90, Rotation::Deg180, Rotation::Deg270][rnd(4) as usize]);
            let level = rnd(4) as u8;
            match rnd(20) {
                0 => g.clear(level),
                1..=8 => g.set(rnd(340) - 10, rnd(340) - 10, level),
                9..=12 => g.fill_rect(-20, rnd(340) - 10, 400, rnd(9), level),
                _ => g.fill_rect(rnd(340) - 10, rnd(340) - 10, rnd(60), rnd(40), level),
            }
            let (have, mut need) = (g.gray_pairs(), exact(&g));
            need.subtract(&have);
            assert!(need.is_empty(), "step {step}: gray pairs not tracked");
        }
        g.set_rotation(Rotation::Deg0);
        g.fill_rect(0, 0, 240, 100, 2);
        g.fill_rect(0, 21, 240, 40, 0);
        let (have, need) = (g.gray_pairs(), exact(&g));
        assert_eq!(have, need, "full-width black/white fills clear their pairs");
        g.clear(3);
        assert!(g.gray_pairs().is_empty());
    }

    #[test]
    fn gray_levels() {
        let mut g = GrayFrame::white();
        g.fill_rect(0, 0, 10, 2, 1);
        assert_eq!(g.get(3, 1), 1);
        assert_eq!(g.get(10, 0), 3);
        let (hi, lo) = g.levels(0);
        // Pixels 0..9 of row 0: bytes 0 (all) and 1 (two leftmost bits).
        assert_eq!(hi & 0xffff, 0x3f00);
        assert_eq!(lo & 0xffff, 0xffff);
    }

    #[test]
    fn pair_set_bounds() {
        let mut s = PairSet::EMPTY;
        assert!(s.is_empty());
        s.insert(3);
        s.insert(159);
        assert_eq!((s.first(), s.last(), s.len()), (Some(3), Some(159), 2));
        assert_eq!(PairSet::ALL.last(), Some(159));
    }
}
