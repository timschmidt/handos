//! Per-pixel drive scheduler.
//!
//! # Model
//!
//! Every refresh gives each pixel one of three drive codes: a black pulse
//! (source VSH for one pulse of `n` frames), a white pulse (VSL), or hold
//! (GND). Each pixel keeps a *charge* `c`, the number of black pulses minus
//! white pulses it has received since it was last white, in `0..=31`:
//! settled white is 0, the gray levels and black are fixed rungs of a
//! [`Ladder`]. A pixel is pulsed one rung per refresh toward the rung of its
//! target level and held once it is there, so the net drive of every pixel
//! is known at all times and returns to zero whenever it is white again: the
//! drive is DC balanced by construction, for any content.
//!
//! The charge is stored bit-sliced, five bit-planes of 32-pixel words
//! (48,000 bytes), so a word of 32 pixels is compared, stepped and encoded
//! with a few dozen bitwise operations.
//!
//! # Controller RAM as the plane store
//!
//! The controller keeps the last uploaded drive codes, and its OLD/NEW bank
//! swap after each refresh maps every code to itself under the symmetric LUT
//! assignment (both bits 1: white, both 0: black, differing: hold). The
//! engine therefore only re-sends the row pairs whose codes change: pairs
//! whose target changed, and pairs where a pixel reached its target during
//! the previous refresh. While a pixel keeps moving in the same direction its
//! code stays in the controller.
//!
//! # Deepening
//!
//! Short pulses leave black at 60 to 70 % of the factory black. Once nothing
//! needs drive, settled black pixels get *boosts*: full-panel refreshes with
//! VCOM swung to the low rail ([`Kind::Deepen`]), which give them ≈20 V and
//! every other pixel 0 V. A boost is worth [`Engine::boost_units`] pulses and
//! is recorded in the pixel's own charge: `c = black + k` means black plus
//! `k` boosts, up to [`MAX_CHARGE`]. A deep pixel that must leave black first
//! gives its boosts back one by one, each with a single long white pulse of
//! exactly the boost's drive ([`Kind::Undo`]), so the balance stays exact per
//! pixel and black pixels that stay black keep their depth.
//!
//! An Undo refresh takes longer than a frame slot. While the image keeps
//! changing, deep pixels therefore give a boost back within
//! [`Engine::boost_units`] normal refreshes, one white pulse in each
//! ([`Engine::undo_in_motion`]). The pixels are chosen before the first of
//! them and get all of them, whatever their target becomes meanwhile, so a
//! boost is always given back whole. (The mirror image
//! of a boost is not available: this controller's high VCOM rail is well
//! above VSH, so no source level holds a pixel at 0 V there.)

use crate::frame::{Image, Mono, PAIR_WORDS, PAIRS, PairSet, WORDS};

/// Largest charge a pixel can hold: the black rung plus its boosts.
pub const MAX_CHARGE: u8 = 31;
/// Bytes of one row pair in one plane.
pub const PAIR_BYTES: usize = PAIR_WORDS * 4;

/// Row bands with their own gray rungs (see [`Ladder::light_tilt`]).
pub const BANDS: usize = 8;

/// Charge rungs of the three non-white levels, in pulses (white is 0).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ladder {
    /// Level 2 (light gray), in the first-scanned (top) rows.
    pub light: u8,
    /// Level 1 (dark gray), in the first-scanned (top) rows.
    pub dark: u8,
    /// Level 0 (black). Charges above it count boosts.
    pub black: u8,
    /// Extra drive for light gray in the rows the gate scan reaches last, in
    /// percent of its rung. Rows scanned late in a frame respond less to the
    /// same pulses (gray at the bottom of the panel comes out lighter); the
    /// gray rungs grow with the cube of the band index over [`BANDS`] row
    /// bands, from 0 % at the top to the tilt at the bottom.
    pub light_tilt: u8,
    /// Extra drive for dark gray in the last-scanned rows (see
    /// [`light_tilt`](Self::light_tilt)).
    pub dark_tilt: u8,
}

impl Ladder {
    /// Rungs as an array indexed by level (0 black … 3 white).
    pub const fn rungs(&self) -> [u8; 4] {
        [self.black, self.dark, self.light, 0]
    }

    /// True if `0 < light < dark < black <= MAX_CHARGE` in every band.
    pub const fn is_valid(&self) -> bool {
        let last = self.band_rungs(BANDS - 1);
        0 < self.light
            && self.light < self.dark
            && self.dark < self.black
            && self.black <= MAX_CHARGE
            && last[2] < last[1]
            && last[1] < self.black
    }

    /// Rungs of row band `b` (0 = top), indexed like [`rungs`](Self::rungs).
    pub const fn band_rungs(&self, b: usize) -> [u8; 4] {
        // Cubic: the response falls off fastest in the last bands.
        const fn grow(g: u8, tilt: u8, b: usize) -> u8 {
            let n = BANDS as u32 - 1;
            let den = 100 * n * n * n;
            (g as u32 + (g as u32 * tilt as u32 * (b * b * b) as u32 + den / 2) / den) as u8
        }
        [self.black, grow(self.dark, self.dark_tilt, b), grow(self.light, self.light_tilt, b), 0]
    }

    /// True if this build has the loops for this ladder: without the feature
    /// `any-rate` only for the 30 FPS preset's black rung.
    pub const fn runs(&self) -> bool {
        cfg!(feature = "any-rate") || self.black == HOT_BLACK
    }

    /// Most boosts a black pixel can hold with this ladder.
    pub const fn max_boosts(&self) -> u8 {
        MAX_CHARGE - self.black
    }
}

/// What a planned refresh does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// Normal pulses toward the targets (normal LUTs, windowed scan).
    Drive,
    /// One boost for settled black pixels below the boost limit (deepening
    /// LUTs, full scan).
    Deepen,
    /// One boost given back by deep pixels that must leave black, as one
    /// long white pulse; pixels below their target get a normal black pulse
    /// in the same refresh, pixels above it wait (undo LUTs, windowed scan).
    Undo,
    /// Balanced shakes of settled white pixels, no net drive (clean LUTs,
    /// full scan). Planned by [`Engine::begin_clean`], and by
    /// [`Engine::begin`] once the image settles after
    /// [`clean_after`](Engine::clean_after) pair-refreshes of motion.
    Clean,
    /// One long refresh for a picture that will not stay: see
    /// [`Engine::stride`] (stride LUTs, full scan).
    Stride,
}

/// A planned refresh.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Refresh {
    /// Kind of refresh.
    pub kind: Kind,
    /// Row pairs whose codes must be (re)written before the refresh.
    pub rewrite: PairSet,
    /// First scanned row.
    pub first_row: u16,
    /// Last scanned row (inclusive).
    pub last_row: u16,
    /// First scanned byte column (8 pixels each).
    pub first_col: u8,
    /// Last scanned byte column (inclusive).
    pub last_col: u8,
}

/// Which RAM plane to encode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Plane {
    /// R10h: 1 for white drive.
    Old,
    /// R13h: 0 for black drive.
    New,
}

/// The drive scheduler. 48,000 bytes of charge plus ~500 bytes of per-pair
/// state; place it in a `static`.
pub struct Engine {
    /// Charge bit-planes, interleaved per word (`c[w][j]` = bit `j` of the
    /// 32 pixels of word `w`), so one base pointer reaches all five.
    c: [[u32; 5]; WORDS],
    /// Per pair: words with pixels in normal drive (bit i = word i), for
    /// the columns of the scan window.
    moving: [u16; PAIRS],
    /// Pairs with pixels that need normal drive.
    active: PairSet,
    /// Pairs with deep pixels that must give boosts back.
    undoing: PairSet,
    /// Pairs that may hold deep pixels (charge above black).
    deep: PairSet,
    /// Pairs whose controller codes are stale for the next plan of the same
    /// kind.
    rewrite: PairSet,
    /// Pairs whose controller codes belong to a `ram_kind` plan and differ
    /// from the normal-drive codes.
    ram_special: PairSet,
    ram_kind: Kind,
    /// Pairs boosted by the planned Deepen refresh.
    boosting: PairSet,
    /// Pairs of the planned Drive refresh already stepped by `encode`.
    stepped: PairSet,
    /// Of `stepped`: pairs with arrived pixels (codes stale next time).
    stepped_rewrite: PairSet,
    /// Pairs whose white-target pixels were stepped while their OLD codes
    /// were encoded (1-bit Drive and Undo); the NEW pass or the commit steps
    /// the black-target ones.
    stepped_old: PairSet,
    /// Of `stepped_old` (Undo): pairs whose white pixels are still deep.
    half_deep: PairSet,
    ladder: Ladder,
    /// Rungs of each row band ([`Ladder::band_rungs`]).
    rungs: [[u8; 4]; BANDS],
    /// Bit-planes of the black rung and of the boost limit.
    kmask: [u32; 5],
    klimit: [u32; 5],
    kind: Kind,
    /// Boosts given to settled black pixels (0 disables deepening; capped at
    /// [`Ladder::max_boosts`]).
    pub boosts: u8,
    /// Drive of one boost in pulses (1..=8); the deepening and undo
    /// waveforms must match it exactly. Change only while no pixel is deep.
    pub boost_units: u8,
    /// Frame slots ([`begin`](Self::begin) calls) that earn one deepening
    /// refresh; 0 = unlimited. Every deepening refresh scans the whole
    /// panel, and each one darkens held white slightly (about 0.05-0.1
    /// camera codes, from the VCOM_DC offset), so the rate is budgeted: up
    /// to [`boosts`](Self::boosts) refreshes are banked, enough to deepen a
    /// page at once, and the bank refills at one refresh per `deepen_refill`
    /// slots (calls of `begin`, and what [`rested`](Self::rested) is told)
    /// and fully at every factory refresh ([`sync`](Self::sync)).
    pub deepen_refill: u16,
    /// Banked slots toward deepening refreshes.
    credit: u32,
    deep_done: bool,
    /// Motion after which the next settled image gets
    /// [`clean_shakes`](Self::clean_shakes) [`Kind::Clean`] refreshes;
    /// 0 = never. Motion counts the row pairs of every Drive refresh, and
    /// [`UNDO_MOTION`] for each row pair that finishes giving boosts back
    /// (Undo). Sustained motion leaves white slightly dark (11 % of the
    /// black-to-white span after 30 s of scrolling) although its drive
    /// balances; the shakes bring it back. The default, 48,000, is about
    /// 10 s of full-screen motion at 30 FPS or six to eight page changes.
    pub clean_after: u32,
    /// Clean refreshes per automatic clean.
    pub clean_shakes: u8,
    motion: u32,
    clean_left: u8,
    /// Changed pairs with deep pixels marked as undoing and active without
    /// a scan; the next commit classifies them.
    unverified: PairSet,
    /// Pairs whose gray target holds gray levels (as of the last change
    /// scan). The other pairs run through the 1-bit kernels.
    gray: PairSet,
    /// Pixels that are giving a boost back in normal refreshes; only valid
    /// in the pairs `giving`. See [`undo_in_motion`](Self::undo_in_motion).
    givers: Option<&'static mut [u32; WORDS]>,
    giving: PairSet,
    /// Per pair: white pulses its givers have had, and the words with them.
    given: [u8; PAIRS],
    giver_words: [u16; PAIRS],
    /// With [`undo_in_motion`](Self::undo_in_motion): the image counts as
    /// moving until it has not changed for this many calls of
    /// [`begin`](Self::begin). 0: always at rest, so only Undo refreshes
    /// take boosts back; 255: always moving, so none does.
    pub motion_slots: u8,
    /// Calls of `begin` since the last change.
    still: u8,
    /// While the picture changes, drive it in long refreshes
    /// ([`Kind::Stride`]) instead of short ones: every pixel that must get
    /// darker takes this many pulses at once, and every one that must get
    /// lighter gives [`boost_units`](Self::boost_units) back. A pixel that
    /// is black for one short refresh only is hardly visible, so moving text
    /// needs fewer pictures with more drive in each. Must be a multiple of
    /// `boost_units` (a power of two) and not above the black rung; otherwise, and with gray
    /// in the image, short refreshes are used. It may change at any time.
    pub stride: Option<u8>,
}

#[inline(always)]
fn cmp(c: &[u32; 5], t: &[u32; 5]) -> (u32, u32) {
    let (mut lt, mut gt, mut eq) = (0u32, 0u32, u32::MAX);
    for j in (0..5).rev() {
        let (a, b) = (c[j], t[j]);
        lt |= eq & !a & b;
        gt |= eq & a & !b;
        eq &= !(a ^ b);
    }
    (lt, gt)
}

/// Target charge planes for levels `(hi, lo)` given the rung masks. White
/// (level 3) is always rung 0 (see [`Ladder::band_rungs`]): no term.
#[inline(always)]
fn target_with(r: &[u32; 20], hi: u32, lo: u32) -> [u32; 5] {
    let nhi = !hi;
    let m = [nhi & !lo, nhi & lo, hi & !lo];
    let mut t = [0u32; 5];
    for (j, tj) in t.iter_mut().enumerate() {
        debug_assert_eq!(r[j * 4 + 3], 0);
        *tj = (m[0] & r[j * 4]) | (m[1] & r[j * 4 + 1]) | (m[2] & r[j * 4 + 2]);
    }
    t
}

/// Pixels whose target level is black.
#[inline(always)]
fn black_target<const GRAY: bool>(hi: u32, lo: u32) -> u32 {
    if GRAY { !hi & !lo } else { !hi }
}

/// `(up, down)` of a word with no deep pixel (every charge at most black).
/// Without `GRAY` the image is 1-bit (`hi == lo`), so "below black" is "not
/// at black" and "above white" is "nonzero".
#[inline(always)]
fn dir_flat<const GRAY: bool>(kmask: &[u32; 5], rungs: &[u32; 20], c: &[u32; 5], hi: u32, lo: u32) -> (u32, u32) {
    if GRAY { cmp(c, &target_with(rungs, hi, lo)) } else { (!hi & !eq_planes(c, kmask), hi & nonzero(c)) }
}

/// `(up, down, undo)` of a word that may hold deep pixels: below target,
/// above target but not deep (normal drive), and deep with a target below
/// black (boosts to give back first).
#[inline(always)]
fn dir_deep<const GRAY: bool>(kmask: &[u32; 5], rungs: &[u32; 20], c: &[u32; 5], hi: u32, lo: u32) -> (u32, u32, u32) {
    let (below, above) = cmp(c, kmask);
    if GRAY {
        let (up, down) = cmp(c, &target_with(rungs, hi, lo));
        (up, down & !above, above & (hi | lo))
    } else {
        (!hi & below, hi & nonzero(c) & !above, hi & above)
    }
}

/// Pixels whose charge equals the constant with bit-planes `k`.
#[inline(always)]
fn eq_planes(c: &[u32; 5], k: &[u32; 5]) -> u32 {
    !((c[0] ^ k[0]) | (c[1] ^ k[1]) | (c[2] ^ k[2]) | (c[3] ^ k[3]) | (c[4] ^ k[4]))
}

/// Pixels with a nonzero charge.
#[inline(always)]
fn nonzero(c: &[u32; 5]) -> u32 {
    c[0] | c[1] | c[2] | c[3] | c[4]
}

/// Step the charges up where `inc` and down where `dec` (disjoint).
#[inline(always)]
fn step(c: &mut [u32; 5], inc: u32, dec: u32) {
    let (mut carry, mut borrow) = (inc, dec);
    for cj in c.iter_mut() {
        let ncarry = *cj & carry;
        let nborrow = !*cj & borrow;
        *cj ^= carry | borrow;
        carry = ncarry;
        borrow = nborrow;
    }
}

/// Step the charges up by one where `inc`.
#[inline(always)]
fn step_up(c: &mut [u32; 5], inc: u32) {
    let mut carry = inc;
    for cj in c.iter_mut() {
        let n = *cj & carry;
        *cj ^= carry;
        carry = n;
    }
}

/// Expand `$body` for `$i` = 0 … 14 (one row pair), unrolled: the in-order
/// core pays several cycles for every taken branch, and constant indices
/// turn the row swap of [`put`] into plain stores.
macro_rules! unroll15 {
    ($i:ident => $body:block) => {{
        {
            let $i = 0usize;
            $body
        }
        {
            let $i = 1usize;
            $body
        }
        {
            let $i = 2usize;
            $body
        }
        {
            let $i = 3usize;
            $body
        }
        {
            let $i = 4usize;
            $body
        }
        {
            let $i = 5usize;
            $body
        }
        {
            let $i = 6usize;
            $body
        }
        {
            let $i = 7usize;
            $body
        }
        {
            let $i = 8usize;
            $body
        }
        {
            let $i = 9usize;
            $body
        }
        {
            let $i = 10usize;
            $body
        }
        {
            let $i = 11usize;
            $body
        }
        {
            let $i = 12usize;
            $body
        }
        {
            let $i = 13usize;
            $body
        }
        {
            let $i = 14usize;
            $body
        }
    }};
}

/// Bit-planes of the charge one below the uniform charge `k` (`k` > 0).
#[inline(always)]
fn planes_minus_one(k: &[u32; 5]) -> [u32; 5] {
    let mut v = *k;
    step_down(&mut v, u32::MAX);
    v
}

/// Step the charges down by one where `dec`.
#[inline(always)]
fn step_down(c: &mut [u32; 5], dec: u32) {
    let mut borrow = dec;
    for cj in c.iter_mut() {
        let n = !*cj & borrow;
        *cj ^= borrow;
        borrow = n;
    }
}

/// Which pixels one stride drives, and what it does to their charge.
struct StrideRule {
    /// Steps of one boost's drive toward black.
    steps: u8,
    /// Bit-planes of the black rung and of one step below it.
    black: [u32; 5],
    unit: [u32; 5],
    /// Highest charge from which all steps stay at or below the black rung.
    flat: [u32; 5],
    /// Highest charge from which all steps, as boosts, stay in the limit.
    deep: [u32; 5],
    /// The limit leaves room for a whole stride above the black rung.
    deepens: bool,
}

impl StrideRule {
    /// `(black, white)` drive of one word of a 1-bit image.
    #[inline(always)]
    fn codes(&self, c: &[u32; 5], hi: u32) -> (u32, u32) {
        let (below, above) = cmp(c, &self.black);
        let (_, over_flat) = cmp(c, &self.flat);
        let (_, over_deep) = cmp(c, &self.deep);
        // Steps that pass the black rung must hit it exactly. Below it a
        // charge is on that grid if it lies whole units under the rung.
        let d = minus(&self.black, c);
        let mut off = 0;
        for (d, u) in d.iter().zip(low_bits(&self.unit)) {
            off |= d & u;
        }
        let crosses = !over_deep & if self.deepens { !(below & off) } else { 0 };
        let up = !hi & (!over_flat | crosses);
        let (small, _) = cmp(c, &self.unit);
        (up, hi & (above | !small))
    }

    /// The charges after the drive that [`codes`](Self::codes) gives.
    #[inline(always)]
    fn step(&self, c: &mut [u32; 5], up: u32, down: u32) {
        let (_, above) = cmp(c, &self.black);
        step_down(c, down & above);
        let mut borrow = 0;
        for (c, u) in c.iter_mut().zip(self.unit) {
            let u = u & down & !above;
            let old = *c;
            *c = old ^ u ^ borrow;
            borrow = (!old & (u | borrow)) | (u & borrow);
        }
        for _ in 0..self.steps {
            let (below, _) = cmp(c, &self.black);
            step_up(c, up & !below);
            let mut carry = 0;
            for (c, u) in c.iter_mut().zip(self.unit) {
                let u = u & up & below;
                let old = *c;
                *c = old ^ u ^ carry;
                carry = (old & (u | carry)) | (u & carry);
            }
        }
    }
}

/// `a - b` per pixel, modulo 32.
#[inline(always)]
fn minus(a: &[u32; 5], b: &[u32; 5]) -> [u32; 5] {
    let mut borrow = 0;
    core::array::from_fn(|j| {
        let (x, y) = (a[j], b[j]);
        let out = x ^ y ^ borrow;
        borrow = (!x & (y | borrow)) | (y & borrow);
        out
    })
}

/// The planes below the lowest set bit of a uniform number: a remainder on
/// division by it, if it is a power of two.
#[inline(always)]
fn low_bits(unit: &[u32; 5]) -> [u32; 5] {
    let mut seen = 0;
    core::array::from_fn(|j| {
        seen |= unit[j];
        !seen
    })
}

const fn planes_of(v: u8) -> [u32; 5] {
    let mut out = [0u32; 5];
    let mut j = 0;
    while j < 5 {
        out[j] = if v >> j & 1 != 0 { u32::MAX } else { 0 };
        j += 1;
    }
    out
}

/// Per-word classification of a pair, for planning.
#[derive(Default)]
struct PairScan {
    /// Words with pixels that need normal drive.
    moving: u32,
    /// Any pixel must give boosts back.
    undo: bool,
    /// Any pixel is deep.
    deep: bool,
    /// Any pixel gave a boost back in the refresh being accounted.
    undid: bool,
}

impl Engine {
    /// An engine assuming an all-white settled panel.
    pub const fn new(ladder: Ladder) -> Self {
        let mut engine = Self::blank();
        engine.set_up(ladder);
        engine
    }

    /// All zeros: a `static` of it takes no room in the program's image,
    /// where [`new`](Self::new) takes all of its 49 KB. Call
    /// [`set_up`](Self::set_up) before anything else.
    pub const fn blank() -> Self {
        Self {
            c: [[0; 5]; WORDS],
            moving: [0; PAIRS],
            active: PairSet::EMPTY,
            undoing: PairSet::EMPTY,
            deep: PairSet::EMPTY,
            rewrite: PairSet::EMPTY,
            ram_special: PairSet::EMPTY,
            ram_kind: Kind::Drive,
            boosting: PairSet::EMPTY,
            stepped: PairSet::EMPTY,
            stepped_rewrite: PairSet::EMPTY,
            stepped_old: PairSet::EMPTY,
            half_deep: PairSet::EMPTY,
            rungs: [[0; 4]; BANDS],
            kmask: [0; 5],
            klimit: [0; 5],
            ladder: Ladder { light: 0, dark: 0, black: 0, light_tilt: 0, dark_tilt: 0 },
            kind: Kind::Drive,
            boosts: 0,
            boost_units: 0,
            deep_done: false,
            deepen_refill: 0,
            credit: 0,
            clean_after: 0,
            clean_shakes: 0,
            motion: 0,
            clean_left: 0,
            unverified: PairSet::EMPTY,
            gray: PairSet::EMPTY,
            givers: None,
            giving: PairSet::EMPTY,
            given: [0; PAIRS],
            giver_words: [0; PAIRS],
            motion_slots: 0,
            still: 0,
            stride: None,
        }
    }

    /// Makes a [`blank`](Self::blank) engine what [`new`](Self::new) gives.
    /// Panics if the ladder does not [run](Ladder::runs) in this build.
    pub const fn set_up(&mut self, ladder: Ladder) {
        assert!(ladder.runs(), "this ladder needs the feature any-rate");
        self.rungs = Self::rung_masks(ladder);
        self.kmask = planes_of(ladder.black);
        self.klimit = planes_of(ladder.black);
        self.ladder = ladder;
        self.boosts = 10;
        self.boost_units = 3;
        self.deep_done = true;
        self.credit = u32::MAX;
        self.clean_after = 48_000;
        self.clean_shakes = 8;
        self.motion_slots = 8;
        self.still = u8::MAX;
    }

    /// Let deep pixels give their boosts back in normal refreshes while the
    /// image moves, so that no picture waits for a long Undo refresh. Needs
    /// one more bit per pixel, which may lie in slow memory: it is read and
    /// written once in [`boost_units`](Self::boost_units) refreshes.
    pub fn undo_in_motion(&mut self, room: &'static mut [u32; WORDS]) {
        if self.giving.is_empty() {
            self.givers = Some(room);
        }
    }

    /// The image has changed a moment ago.
    fn moves(&self) -> bool {
        self.still < self.motion_slots || self.motion_slots == u8::MAX
    }

    /// Boosts can be given back in normal refreshes now.
    fn gives_in_motion(&self) -> bool {
        self.givers.is_some() && self.moves()
    }

    /// Steps of `boost_units` pulses in the black drive of one
    /// [`stride`](Self::stride), if strides are on and possible.
    fn stride_steps(&self) -> Option<u8> {
        let (up, unit) = (self.stride?, self.boost_units);
        let fits = unit.is_power_of_two() && up.is_multiple_of(unit) && up > 0 && up <= self.ladder.black;
        (fits && self.gray.is_empty()).then(|| up / unit)
    }

    /// Whether a stride would move any pixel.
    #[inline(never)]
    fn can_stride(&self, image: &Mono) -> bool {
        if self.active.is_empty() && self.undoing.is_empty() {
            return false;
        }
        let Some(rule) = self.stride_rule() else { return false };
        self.c.iter().enumerate().any(|(w, c)| {
            let (up, down) = rule.codes(c, image.levels(w).0);
            up | down != 0
        })
    }

    fn stride_rule(&self) -> Option<StrideRule> {
        let steps = self.stride_steps()?;
        let (black, unit) = (self.ladder.black, self.boost_units);
        let limit = black + self.boosts.min(self.ladder.max_boosts());
        Some(StrideRule {
            steps,
            black: self.kmask,
            unit: planes_of(unit),
            flat: planes_of(black - unit * steps),
            deep: planes_of(limit.saturating_sub(steps).max(black)),
            deepens: limit >= black + steps,
        })
    }

    /// Codes of pair `p` in a stride, which is only planned for images
    /// without gray. A few ms for all pairs do not matter before a refresh of
    /// 0.1 s, so none of this takes room in instruction RAM.
    #[inline(never)]
    fn encode_stride<const REV: bool>(&self, image: &Mono, p: usize, old: bool, dst: &mut [u32; PAIR_WORDS]) {
        let Some(rule) = self.stride_rule() else { return };
        for i in 0..PAIR_WORDS {
            let w = p * PAIR_WORDS + i;
            let (up, down) = rule.codes(&self.c[w], image.levels(w).0);
            put::<REV>(dst, i, if old { down } else { !up });
        }
    }

    /// Account a stride: the pixels that [`encode`](Self::encode) coded.
    #[inline(never)]
    fn commit_stride(&mut self, image: &Mono) -> u32 {
        let Some(rule) = self.stride_rule() else { return 0 };
        let mut n = 0;
        for p in 0..PAIRS {
            let mut any = 0;
            for w in p * PAIR_WORDS..(p + 1) * PAIR_WORDS {
                let c = &mut self.c[w];
                let (up, down) = rule.codes(c, image.levels(w).0);
                any |= up | down;
                rule.step(c, up, down);
            }
            if any != 0 {
                n += 1;
                // The scan looks for boosts only where it is told of some.
                self.deep.insert(p);
                let undoing = self.undoing.contains(p);
                self.refresh_pair_state(image, p);
                if undoing && !self.undoing.contains(p) {
                    self.motion = self.motion.saturating_add(UNDO_MOTION);
                }
            }
        }
        // The next plan needs other codes nearly everywhere.
        self.rewrite = PairSet::ALL;
        self.deep_done = false;
        self.motion = self.motion.saturating_add(n * u32::from(self.boost_units));
        n
    }

    /// Choose the pixels that give a boost back in the next `boost_units`
    /// normal refreshes, in every pair that has some and is not at it yet.
    fn start_giving(&mut self, image: &impl Image) {
        let mut set = self.undoing;
        set.subtract(&self.giving);
        let Some(givers) = &mut self.givers else { return };
        for p in set.iter() {
            let w0 = p * PAIR_WORDS;
            let mut words = 0;
            for w in w0..w0 + PAIR_WORDS {
                let (hi, lo) = image.levels(w);
                let deep = if hi | lo == 0 { 0 } else { (hi | lo) & cmp(&self.c[w], &self.kmask).1 };
                givers[w] = deep;
                words |= (any_bit(deep) as u16) << (w - w0);
            }
            if words == 0 {
                self.undoing.remove(p);
                continue;
            }
            self.giving.insert(p);
            self.given[p] = 0;
            self.giver_words[p] = words;
            self.active.insert(p);
            self.moving[p] |= words;
            self.rewrite.insert(p);
        }
    }

    /// Add the white pulses of the givers to OLD codes as
    /// [`encode`](Self::encode) has written them.
    fn encode_givers<const REV: bool>(&self, first: usize, out: &mut [u32]) {
        let Some(givers) = &self.givers else { return };
        let (pairs, _) = out.as_chunks_mut::<PAIR_WORDS>();
        let n = pairs.len();
        for (k, dst) in pairs.iter_mut().enumerate() {
            let p = first + if REV { n - 1 - k } else { k };
            if !self.giving.contains(p) {
                continue;
            }
            let mut codes = [0; PAIR_WORDS];
            for (i, g) in givers[p * PAIR_WORDS..(p + 1) * PAIR_WORDS].iter().enumerate() {
                put::<REV>(&mut codes, i, *g);
            }
            for (d, c) in dst.iter_mut().zip(codes) {
                *d |= c;
            }
        }
    }

    /// Account one normal refresh for the givers. After the last one they
    /// have given a whole boost back.
    fn step_givers(&mut self, image: &impl Image) {
        let set = self.giving;
        for p in set.iter() {
            self.given[p] += 1;
            if self.given[p] < self.boost_units {
                // The kernels know only the other pixels.
                self.active.insert(p);
                self.moving[p] |= self.giver_words[p];
                continue;
            }
            self.giving.remove(p);
            let w0 = p * PAIR_WORDS;
            if let Some(givers) = &self.givers {
                for (c, g) in self.c[w0..w0 + PAIR_WORDS].iter_mut().zip(&givers[w0..w0 + PAIR_WORDS]) {
                    step_down(c, *g);
                }
            }
            self.rewrite.insert(p);
            self.refresh_pair_state(image, p);
            if !self.undoing.contains(p) {
                self.motion = self.motion.saturating_add(UNDO_MOTION);
            }
        }
    }

    const fn rung_masks(l: Ladder) -> [[u8; 4]; BANDS] {
        let mut out = [[0u8; 4]; BANDS];
        let mut b = 0;
        while b < BANDS {
            out[b] = l.band_rungs(b);
            b += 1;
        }
        out
    }

    /// Rung bit-planes of the band of pair `p`: entry `j * 4 + level` is all
    /// ones where bit `j` of that level's rung is set. Pure, so the compiler
    /// hoists it out of word loops (and drops it for 1-bit images).
    #[inline(always)]
    fn band(&self, p: usize) -> [u32; 20] {
        let r = self.rungs[p * BANDS / PAIRS];
        let mut out = [0u32; 20];
        for (k, o) in out.iter_mut().enumerate() {
            *o = 0u32.wrapping_sub(u32::from(r[k % 4] >> (k / 4) & 1));
        }
        out
    }

    /// The ladder.
    pub fn ladder(&self) -> Ladder {
        self.ladder
    }

    #[inline(always)]
    fn load(&self, w: usize) -> [u32; 5] {
        self.c[w]
    }

    /// Declare that the panel shows `image` settled, with black pixels at the
    /// black rung and gray levels 2/1 shown as white/black (as a factory
    /// refresh of [`Image::mono_byte`] leaves them). Consumes the image's
    /// change record. The controller RAM is assumed unknown.
    pub fn sync(&mut self, image: &mut impl Image) {
        let black = self.ladder.black;
        for w in 0..WORDS {
            let (hi, _) = image.levels(w);
            for j in 0..5 {
                self.c[w][j] = if black >> j & 1 != 0 { !hi } else { 0 };
            }
        }
        image.clear_changes();
        // A factory refresh resets the panel: the deepening bank is full and
        // no motion ghost is left.
        self.credit = u32::MAX;
        self.motion = 0;
        self.clean_left = 0;
        self.active = PairSet::EMPTY;
        self.undoing = PairSet::EMPTY;
        self.deep = PairSet::EMPTY;
        self.boosting = PairSet::EMPTY;
        self.ram_special = PairSet::EMPTY;
        self.unverified = PairSet::EMPTY;
        self.giving = PairSet::EMPTY;
        self.still = u8::MAX;
        self.rewrite = PairSet::ALL;
        // Black and white pixels are settled; only gray ones may move.
        self.gray = PairSet::EMPTY;
        if image.has_gray() {
            for p in 0..PAIRS {
                if pair_has_gray(image, p) {
                    self.gray.insert(p);
                    self.refresh_pair_state(image, p);
                }
            }
        }
        self.deep_done = false;
    }

    /// The charge of every black pixel, if `image` stands there as it will
    /// stay: no gray, every white pixel at 0 and all the black ones alike,
    /// boosts included. After the supplies were away, or in the next run of
    /// the program, [`take_up`](Self::take_up) goes on from there.
    pub fn stands(&self, image: &impl Image) -> Option<u8> {
        if image.has_gray() || !self.settled() || !self.giving.is_empty() {
            return None;
        }
        let black = self.ladder.black;
        (black..=black + self.ladder.max_boosts()).find(|&charge| {
            let k = planes_of(charge);
            self.c.iter().enumerate().all(|(w, c)| {
                let (hi, _) = image.levels(w);
                c.iter().zip(k).all(|(&c, k)| c == k & !hi)
            })
        })
    }

    /// Declare that the panel shows `image` as [`stands`](Self::stands) had
    /// found it, instead of a factory refresh. Like [`sync`](Self::sync)
    /// otherwise. Returns false and changes nothing if that cannot be.
    pub fn take_up(&mut self, image: &mut impl Image, charge: u8) -> bool {
        let black = self.ladder.black;
        if image.has_gray() || !(black..=black + self.ladder.max_boosts()).contains(&charge) {
            return false;
        }
        self.sync(image);
        let k = planes_of(charge);
        for (w, c) in self.c.iter_mut().enumerate() {
            let (hi, _) = image.levels(w);
            *c = k.map(|k| k & !hi);
        }
        // So that the scan looks for boosts at all.
        self.deep = PairSet::ALL;
        for p in 0..PAIRS {
            self.refresh_pair_state(&*image, p);
        }
        true
    }

    /// Change the ladder. Only valid when every pixel is white (charge 0),
    /// for example right after [`sync`](Self::sync) with a white image;
    /// otherwise the charges would be reinterpreted. Returns false and
    /// changes nothing if the ladder is invalid or the panel is not white.
    pub fn set_ladder(&mut self, ladder: Ladder) -> bool {
        if !ladder.is_valid() || !ladder.runs() || self.c.iter().any(|p| p.iter().any(|&w| w != 0)) {
            return false;
        }
        self.ladder = ladder;
        self.rungs = Self::rung_masks(ladder);
        self.kmask = planes_of(ladder.black);
        true
    }

    /// Forget what the controller RAM holds (after a reset or power cycle):
    /// the next refresh rewrites every pair.
    pub fn ram_lost(&mut self) {
        self.rewrite = PairSet::ALL;
        self.ram_special = PairSet::EMPTY;
    }

    /// Charge of a pixel (native coordinates).
    pub fn charge(&self, x: usize, y: usize) -> u8 {
        let (w, m) = crate::frame::bit(x, y);
        (0..5).map(|j| u8::from(self.c[w][j] & m != 0) << j).sum()
    }

    /// Boosts a pixel holds (native coordinates).
    pub fn boosts_of(&self, x: usize, y: usize) -> u8 {
        self.charge(x, y).saturating_sub(self.ladder.black)
    }

    /// Net drive of a pixel in pulse units: its charge, with each boost
    /// counted as [`boost_units`](Self::boost_units) pulses.
    pub fn net_drive(&self, x: usize, y: usize) -> u32 {
        let c = u32::from(self.charge(x, y));
        let black = u32::from(self.ladder.black);
        if c <= black {
            return c;
        }
        // Pulses of a boost that is being given back.
        let (w, m) = crate::frame::bit(x, y);
        let p = w / PAIR_WORDS;
        let gives = self.giving.contains(p) && self.givers.as_ref().is_some_and(|g| g[w] & m != 0);
        black + u32::from(self.boost_units) * (c - black) - if gives { u32::from(self.given[p]) } else { 0 }
    }

    /// True if the next [`begin`](Self::begin) may plan a refresh: drive,
    /// undo, or deepening that the budget allows now
    /// ([`deepen_refill`](Self::deepen_refill)).
    pub fn busy(&self) -> bool {
        !self.active.is_empty()
            || !self.undoing.is_empty()
            || self.clean_due()
            || (!self.deep_done && self.credit.saturating_add(1) >= u32::from(self.deepen_refill))
    }

    /// True if the image is as it will stay: nothing to drive, to clean or to
    /// deepen, now or once the budget allows it. Only valid right after
    /// [`begin`](Self::begin) returned `None`.
    pub fn finished(&self) -> bool {
        self.settled() && !self.clean_due() && self.deep_done
    }

    /// So many frame slots went by without a call of [`begin`](Self::begin),
    /// because the application slept. They earn deepening like the others
    /// ([`deepen_refill`](Self::deepen_refill)).
    pub fn rested(&mut self, slots: u32) {
        let bank = u32::from(self.deepen_refill) * u32::from(self.boosts);
        self.credit = self.credit.saturating_add(slots).min(bank);
    }

    /// An automatic clean is running, or due once the image settles.
    fn clean_due(&self) -> bool {
        self.clean_left > 0 || (self.clean_after != 0 && self.clean_shakes != 0 && self.motion >= self.clean_after)
    }

    /// True if no pixel needs normal drive or undo.
    pub fn settled(&self) -> bool {
        self.active.is_empty() && self.undoing.is_empty()
    }

    /// Classify every word of pair `p`.
    fn scan_pair<const GRAY: bool>(&self, image: &impl Image, p: usize) -> PairScan {
        let (kmask, rungs) = (self.kmask, self.band(p));
        let w0 = p * PAIR_WORDS;
        let c: &[[u32; 5]; PAIR_WORDS] = self.c[w0..w0 + PAIR_WORDS].try_into().unwrap();
        let (mut undo_any, mut deep_any, mut moving) = (0u32, 0u32, 0u32);
        if GRAY || self.deep.contains(p) {
            for (i, v) in c.iter().enumerate() {
                let (hi, lo) = image.levels(w0 + i);
                let (up, down, undo) = dir_deep::<GRAY>(&kmask, &rungs, v, hi, lo);
                let (_, above) = cmp(v, &kmask);
                undo_any |= undo;
                deep_any |= above;
                moving |= any_bit(up | down) << i;
            }
        } else {
            unroll15!(i => {
                let (hi, lo) = image.levels(w0 + i);
                let (up, down) = dir_flat::<false>(&kmask, &rungs, &c[i], hi, lo);
                moving |= any_bit(up | down) << i;
            });
        }
        PairScan { moving, undo: undo_any != 0, deep: deep_any != 0, undid: false }
    }

    /// Recompute the flags and driven columns of pair `p` from scratch.
    fn refresh_pair_state(&mut self, image: &impl Image, p: usize) {
        let s = if image.has_gray() { self.scan_pair::<true>(image, p) } else { self.scan_pair::<false>(image, p) };
        self.active.set(p, s.moving != 0);
        self.moving[p] = s.moving as u16;
        self.undoing.set(p, s.undo);
        self.deep.set(p, s.deep);
    }

    /// Cheap version for changed pairs without deep pixels: active if any
    /// pixel is off target (stops at the first one), scanned at full width
    /// until the next commit measures the columns.
    #[inline(always)]
    fn mark_if_moving(&mut self, image: &impl Image, p: usize) {
        if self.deep.contains(p) {
            // Whether any pixel must give boosts back, stopping at the first
            // (precise: an Undo refresh costs a long slot). Whether any
            // pixel moves is assumed from any pixel off its target: the
            // next refresh steps and classifies the pair anyway (its commit
            // measures every word), and meanwhile pixels with nothing to do
            // only get hold codes. Nothing off target (an identical
            // redraw): nothing to do.
            let w0 = p * PAIR_WORDS;
            let c: &[[u32; 5]; PAIR_WORDS] = self.c[w0..w0 + PAIR_WORDS].try_into().unwrap();
            let (touched, undo) = if image.has_gray() {
                let rungs = self.band(p);
                let mut touched = false;
                let undo = c.iter().enumerate().any(|(i, v)| {
                    let (hi, lo) = image.levels(w0 + i);
                    // Black and white only: the 1-bit directions (cheaper).
                    let (up, down, undo) = if hi == lo {
                        dir_deep::<false>(&self.kmask, &rungs, v, hi, hi)
                    } else {
                        dir_deep::<true>(&self.kmask, &rungs, v, hi, lo)
                    };
                    touched |= up | down != 0;
                    undo != 0
                });
                (touched | undo, undo)
            } else {
                by_black!(false, self.ladder.black, K => deep_touched::<K>(&self.kmask, image, w0, c))
            };
            if !touched {
                return;
            }
            self.undoing.set(p, undo);
            self.active.insert(p);
            self.unverified.insert(p);
            self.moving[p] = ALL_WORDS;
            return;
        }
        let moving =
            if image.has_gray() { self.any_moving::<true>(image, p) } else { self.any_moving::<false>(image, p) };
        if moving {
            self.active.insert(p);
            self.moving[p] = ALL_WORDS;
        } else {
            self.active.remove(p);
        }
    }

    fn any_moving<const GRAY: bool>(&self, image: &impl Image, p: usize) -> bool {
        let w0 = p * PAIR_WORDS;
        if !GRAY {
            let c: &[[u32; 5]; PAIR_WORDS] = self.c[w0..w0 + PAIR_WORDS].try_into().unwrap();
            return by_black!(false, self.ladder.black, K => flat_moving::<K>(&self.kmask, image, w0, c));
        }
        let (kmask, rungs) = (self.kmask, self.band(p));
        (w0..w0 + PAIR_WORDS).any(|w| {
            let (hi, lo) = image.levels(w);
            let c = self.load(w);
            let (up, down) = if hi == lo {
                dir_flat::<false>(&kmask, &rungs, &c, hi, hi)
            } else {
                dir_flat::<true>(&kmask, &rungs, &c, hi, lo)
            };
            up | down != 0
        })
    }

    /// Pairs to rewrite for a plan of `kind` whose special pairs (codes
    /// that differ from normal drive) are `special`.
    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    fn plan_rewrite(&mut self, kind: Kind, special: PairSet) -> PairSet {
        let mut set = self.rewrite;
        if self.ram_kind == kind {
            let mut both = special;
            both.intersect(&self.ram_special);
            let mut either = special;
            either.union(&self.ram_special);
            either.subtract(&both);
            set.union(&either);
        } else {
            set.union(&self.ram_special);
            set.union(&special);
        }
        self.rewrite = set;
        self.ram_special = special;
        self.ram_kind = kind;
        set
    }

    /// Plan a [`Kind::Clean`] refresh: every settled white pixel (white
    /// target, charge 0) is coded for a balanced shake, everything else
    /// holds. Charges do not change. Afterwards call
    /// [`ram_lost`](Self::ram_lost): the controller RAM then holds clean
    /// codes.
    pub fn begin_clean(&mut self) -> Refresh {
        self.kind = Kind::Clean;
        Self::full_window(Kind::Clean, PairSet::ALL)
    }

    fn full_window(kind: Kind, rewrite: PairSet) -> Refresh {
        Refresh {
            kind,
            rewrite,
            first_row: 0,
            last_row: crate::frame::HEIGHT as u16 - 1,
            first_col: 0,
            last_col: crate::frame::ROW_BYTES as u8 - 1,
        }
    }

    /// Plan the next refresh for `image`. Consumes the image's change
    /// record. Returns `None` when nothing needs to happen; with no changes
    /// and nothing pending this costs a few word compares.
    ///
    /// While deep pixels give boosts back, undo refreshes alternate with
    /// normal drive, starting with drive; or there are none, see
    /// [`undo_in_motion`](Self::undo_in_motion).
    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    pub fn begin(&mut self, image: &mut impl Image) -> Option<Refresh> {
        let bank = u32::from(self.deepen_refill) * u32::from(self.boosts);
        self.credit = self.credit.saturating_add(1).min(bank);
        let dirty = image.changes();
        self.still = self.still.saturating_add(1);
        if !dirty.is_empty() {
            self.still = 0;
            image.clear_changes();
            // Pairs to re-send: changed pairs active before or after.
            let mut resend = self.active;
            let maybe_gray = image.gray_pairs();
            let mut p = 0;
            while p < PAIRS {
                if dirty.contains(p) {
                    let gray = maybe_gray.contains(p) && pair_has_gray(&*image, p);
                    self.gray.set(p, gray);
                    if gray {
                        self.mark_if_moving(&*image, p);
                    } else {
                        self.mark_if_moving(&Mono(image.planes().0), p);
                    }
                }
                p += 1;
            }
            let mut moving = self.active;
            moving.union(&self.undoing);
            moving.intersect(&dirty);
            if !moving.is_empty() {
                self.deep_done = false;
            }
            resend.intersect(&dirty);
            resend.union(&moving);
            self.rewrite.union(&resend);
        }
        let stride = self.stride_steps().is_some();
        if stride && self.giving.is_empty() && self.moves() && self.can_stride(&Mono(image.planes().0)) {
            self.clean_left = 0;
            self.kind = Kind::Stride;
            // Almost every code differs from the last refresh's.
            self.rewrite = PairSet::ALL;
            let rewrite = self.plan_rewrite(Kind::Stride, PairSet::ALL);
            return Some(Self::full_window(Kind::Stride, rewrite));
        }
        let moves = self.gives_in_motion();
        if moves && !stride && !self.undoing.is_empty() {
            self.start_giving(&*image);
        }
        // Undo and Drive alternate. After a change, Drive goes first if
        // pairs without deep pixels need it, so new content cuts in at once.
        let mut known = self.active;
        known.subtract(&self.unverified);
        let undo_turn = !self.undoing.is_empty()
            && !moves
            && self.giving.is_empty()
            && (known.is_empty() || self.kind == Kind::Drive);
        if undo_turn {
            self.clean_left = 0;
            self.kind = Kind::Undo;
            let mut special = self.undoing;
            special.union(&self.active);
            let rewrite = self.plan_rewrite(Kind::Undo, special);
            return Some(Refresh {
                kind: Kind::Undo,
                rewrite,
                first_row: 2 * special.first()? as u16,
                last_row: 2 * special.last()? as u16 + 1,
                first_col: 0,
                last_col: crate::frame::ROW_BYTES as u8 - 1,
            });
        }
        if !self.active.is_empty() {
            // A change interrupts an automatic clean; it starts over once
            // the image settles again.
            self.clean_left = 0;
            self.kind = Kind::Drive;
            let rewrite = self.plan_rewrite(Kind::Drive, PairSet::EMPTY);
            let (first, last) = (self.active.first()?, self.active.last()?);
            let mut words = 0;
            for p in first..=last {
                if self.active.contains(p) {
                    words |= u32::from(self.moving[p]);
                }
            }
            let range = cols_range(words_to_cols(words));
            let (mut c0, mut c1) = (range as u8, (range >> 8) as u8);
            if c0 > c1 {
                (c0, c1) = (0, 29);
            }
            return Some(Refresh {
                kind: Kind::Drive,
                rewrite,
                first_row: 2 * first as u16,
                last_row: 2 * last as u16 + 1,
                first_col: c0,
                last_col: c1,
            });
        }
        if self.clean_due() {
            // Settled after enough motion: shake white before deepening.
            if self.clean_left == 0 {
                self.clean_left = self.clean_shakes;
            }
            self.clean_left -= 1;
            if self.clean_left == 0 {
                self.motion = 0;
            }
            self.kind = Kind::Clean;
            let rewrite = self.plan_rewrite(Kind::Clean, PairSet::ALL);
            return Some(Self::full_window(Kind::Clean, rewrite));
        }
        let limit = self.boosts.min(self.ladder.max_boosts());
        if self.deep_done || limit == 0 {
            self.deep_done = true;
            return None;
        }
        let cost = u32::from(self.deepen_refill);
        if self.credit < cost {
            // Out of budget: try again later (cheap, nothing is scanned).
            return None;
        }
        // Deepen: pairs with settled black pixels below the boost limit.
        self.klimit = planes_of(self.ladder.black + limit);
        let mut boosting = PairSet::EMPTY;
        let gray = image.has_gray();
        let (black, top) = (self.ladder.black, self.ladder.black + limit);
        for p in 0..PAIRS {
            let w0 = p * PAIR_WORDS;
            let c: &[[u32; 5]; PAIR_WORDS] = self.c[w0..w0 + PAIR_WORDS].try_into().unwrap();
            let any = if gray && self.gray.contains(p) {
                boost_scan::<true, 0, 0>(&self.kmask, &self.klimit, image, w0, c)
            } else {
                let mono = Mono(image.planes().0);
                by_limit!(false, black, top, K, L => boost_scan::<false, K, L>(&self.kmask, &self.klimit, &mono, w0, c))
            };
            boosting.set(p, any);
        }
        if boosting.is_empty() {
            self.deep_done = true;
            return None;
        }
        self.kind = Kind::Deepen;
        self.credit -= cost;
        self.boosting = boosting;
        let rewrite = self.plan_rewrite(Kind::Deepen, boosting);
        Some(Self::full_window(Kind::Deepen, rewrite))
    }

    /// Write into `out` the levels of `image`, except that every pixel that
    /// must get lighter (charge above its target rung, target not black) is
    /// white, and so is every white pixel with a gray target: it waits.
    /// Showing `out` first and `image` afterwards reaches every gray level
    /// from white, the only direction in which this panel's gray is
    /// reproducible (white pulses act about three times faster than black
    /// ones), and no gray pixel is held through the first phase: its undo
    /// refreshes (55 ms each) lighten held gray in the rows scanned late
    /// (at night, dark gray 49 → 34–41 % in the bottom half). Marks all of
    /// `out` as changed.
    pub fn via_white(&self, image: &impl Image, out: &mut crate::frame::GrayFrame) {
        let gray = image.has_gray();
        for w in 0..WORDS {
            let (hi, lo) = image.levels(w);
            let c = self.load(w);
            let lighter = if gray {
                let (_, gt) = cmp(&c, &target_with(&self.band(w / PAIR_WORDS), hi, lo));
                (gt & !black_target::<true>(hi, lo)) | ((hi ^ lo) & !nonzero(&c))
            } else {
                hi & nonzero(&c)
            };
            out.set_levels(w, hi | lighter, lo | lighter);
        }
        out.mark_all_changed();
    }

    /// Pairs whose controller codes are stale while nothing is planned:
    /// write them (with [`encode`](Self::encode)) before the panel goes
    /// idle, so the next change only sends its own pairs. Returns the set
    /// and marks it clean; only valid right after [`begin`](Self::begin)
    /// returned `None`.
    pub fn take_idle_rewrite(&mut self) -> PairSet {
        let mut set = self.rewrite;
        set.union(&self.ram_special);
        self.kind = Kind::Drive;
        self.ram_kind = Kind::Drive;
        self.rewrite = PairSet::EMPTY;
        self.ram_special = PairSet::EMPTY;
        set
    }

    /// Encode `plane` for row pairs `first..first + out.len() / PAIR_WORDS`
    /// of the planned refresh into `out`. Each word holds four controller
    /// bytes in little-endian order (see [`words_as_bytes`]); `out.len()`
    /// must be a multiple of [`PAIR_WORDS`].
    ///
    /// Encode a pair's [`Plane::Old`] before its [`Plane::New`] (the order
    /// the controller takes them in): during a normal-drive refresh, encoding
    /// the new plane of a driven pair also accounts its step, which
    /// [`commit`](Self::commit) then skips. If the refresh is not started
    /// after all, those pixels are off by one pulse, as after a hung refresh.
    pub fn encode(&mut self, image: &impl Image, plane: Plane, first: usize, out: &mut [u32]) {
        if image.has_gray() {
            self.encode_g::<true, false>(image, plane, first, out)
        } else {
            self.encode_g::<false, false>(&Mono(image.planes().0), plane, first, out)
        }
        if plane == Plane::Old && self.kind == Kind::Drive && !self.giving.is_empty() {
            self.encode_givers::<false>(first, out);
        }
    }

    /// [`encode`](Self::encode) with the rows of `out` in reverse order
    /// (last row first), for RAM addressed bottom-up as in fast mode (see
    /// [`GUARD_ROWS`](crate::driver::GUARD_ROWS)).
    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    pub fn encode_reversed(&mut self, image: &impl Image, plane: Plane, first: usize, out: &mut [u32]) {
        if image.has_gray() {
            self.encode_g::<true, true>(image, plane, first, out)
        } else {
            self.encode_g::<false, true>(&Mono(image.planes().0), plane, first, out)
        }
        if plane == Plane::Old && self.kind == Kind::Drive && !self.giving.is_empty() {
            self.encode_givers::<true>(first, out);
        }
    }

    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    fn encode_g<const GRAY: bool, const REV: bool>(
        &mut self,
        image: &impl Image,
        plane: Plane,
        first: usize,
        out: &mut [u32],
    ) {
        let old = plane == Plane::Old;
        if !GRAY && matches!(self.kind, Kind::Drive | Kind::Undo) {
            // 1-bit Drive and Undo: each plane pass steps its half.
            let black = self.ladder.black;
            by_black!(false, black, K => self.halves::<REV, K>(image, old, first, out));
            return;
        }
        if GRAY && matches!(self.kind, Kind::Drive | Kind::Undo) {
            return self.gray_halves::<REV>(image, old, first, out);
        }
        let npairs = out.len() / PAIR_WORDS;
        for k in 0..npairs {
            let p = first + k;
            let slot = if REV { npairs - 1 - k } else { k };
            let dst: &mut [u32; PAIR_WORDS] =
                (&mut out[slot * PAIR_WORDS..(slot + 1) * PAIR_WORDS]).try_into().unwrap();
            if GRAY && !self.gray.contains(p) {
                // No gray pixels: the 1-bit kernels.
                let mono = Mono(image.planes().0);
                self.encode_pair::<false, REV>(&mono, p, old, dst);
                continue;
            }
            self.encode_pair::<GRAY, REV>(image, p, old, dst);
        }
    }

    /// [`encode_g`](Self::encode_g) for a gray image in a Drive or Undo
    /// refresh: runs of pairs without gray pixels go to the 1-bit
    /// [`halves`](Self::halves) in one call each (a call per pair costs
    /// about as much as the kernels' bookkeeping).
    #[inline(always)]
    fn gray_halves<const REV: bool>(&mut self, image: &impl Image, old: bool, first: usize, out: &mut [u32]) {
        let npairs = out.len() / PAIR_WORDS;
        let mut k = 0;
        while k < npairs {
            let p = first + k;
            if self.gray.contains(p) {
                let slot = if REV { npairs - 1 - k } else { k };
                let dst: &mut [u32; PAIR_WORDS] =
                    (&mut out[slot * PAIR_WORDS..(slot + 1) * PAIR_WORDS]).try_into().unwrap();
                self.encode_pair::<true, REV>(image, p, old, dst);
                k += 1;
                continue;
            }
            let mut end = k + 1;
            while end < npairs && !self.gray.contains(first + end) {
                end += 1;
            }
            // With REV the run's slots are reversed too, and contiguous.
            let words = if REV {
                (npairs - end) * PAIR_WORDS..(npairs - k) * PAIR_WORDS
            } else {
                k * PAIR_WORDS..end * PAIR_WORDS
            };
            let mono = Mono(image.planes().0);
            let black = self.ladder.black;
            by_black!(false, black, K => self.halves::<REV, K>(&mono, old, p, &mut out[words]));
            k = end;
        }
    }

    /// [`encode_g`](Self::encode_g) for a 1-bit Drive or Undo refresh with
    /// black rung `K` (0: any): each pair steps its half of the refresh
    /// with this plane's codes where it can.
    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    fn halves<const REV: bool, const K: u8>(&mut self, image: &impl Image, old: bool, first: usize, out: &mut [u32]) {
        if K == 0 {
            return self.halves_flash::<REV>(image, old, first, out);
        }
        self.halves_body::<REV, K>(image, old, first, out)
    }

    /// [`halves`](Self::halves) for the generic instance, kept out of IRAM.
    #[inline(never)]
    fn halves_flash<const REV: bool>(&mut self, image: &impl Image, old: bool, first: usize, out: &mut [u32]) {
        self.halves_body::<REV, 0>(image, old, first, out)
    }

    #[inline(always)]
    fn halves_body<const REV: bool, const K: u8>(
        &mut self,
        image: &impl Image,
        old: bool,
        first: usize,
        out: &mut [u32],
    ) {
        let npairs = out.len() / PAIR_WORDS;
        assert!(first + npairs <= PAIRS);
        let undo = self.kind == Kind::Undo;
        for k in 0..npairs {
            let p = first + k;
            let slot = if REV { npairs - 1 - k } else { k };
            let dst: &mut [u32; PAIR_WORDS] =
                (&mut out[slot * PAIR_WORDS..(slot + 1) * PAIR_WORDS]).try_into().unwrap();
            let deep = self.deep.contains(p);
            let done = if undo {
                self.undo_half::<REV, K>(image, p, old, deep, dst)
            } else {
                self.drive_half::<REV, K>(image, p, old, deep, dst)
            };
            if !done {
                self.encode_pair::<false, REV>(image, p, old, dst);
            }
        }
    }

    /// Encode plane `old` of pair `p` into `dst`, stepping the pair as well
    /// where the refresh allows.
    #[inline(never)]
    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    fn encode_pair<const GRAY: bool, const REV: bool>(
        &mut self,
        image: &impl Image,
        p: usize,
        old: bool,
        dst: &mut [u32; PAIR_WORDS],
    ) {
        static NO_RUNGS: [u32; 20] = [0; 20];
        if self.kind == Kind::Stride {
            return self.encode_stride::<REV>(&Mono(image.planes().0), p, old, dst);
        }
        if !GRAY && self.kind == Kind::Drive && !self.deep.contains(p) {
            // Hot path, 1-bit normal drive: unrolled kernels that write
            // straight into `dst`, rows swapped on the way with `REV`.
            let w = p * PAIR_WORDS;
            let (kmask, black) = (self.kmask, self.ladder.black);
            {
                let pc: &[[u32; 5]; PAIR_WORDS] = self.c[w..w + PAIR_WORDS].try_into().unwrap();
                if old {
                    // Independent of the black rung.
                    encode_flat::<false, REV, 0>(&kmask, &NO_RUNGS, image, w, pc, true, dst);
                } else {
                    by_black!(false, black, K => encode_flat::<false, REV, K>(&kmask, &NO_RUNGS, image, w, pc, false, dst));
                }
            }
            return;
        }
        let mut tmp = [0u32; PAIR_WORDS];
        let direct = !REV || !GRAY;
        let pair: &mut [u32; PAIR_WORDS] = if direct { dst } else { &mut tmp };
        match self.kind {
            Kind::Drive if !self.deep.contains(p) => {
                // Gray normal drive.
                let w = p * PAIR_WORDS;
                let (kmask, rungs) = (self.kmask, self.band(p));
                if !old && self.active.contains(p) && !self.stepped.contains(p) {
                    let pc: &mut [[u32; 5]; PAIR_WORDS] = (&mut self.c[w..w + PAIR_WORDS]).try_into().unwrap();
                    let (arrived, wmask) = step_flat::<GRAY, true, false, 0, false>(
                        &kmask,
                        &rungs,
                        image,
                        w,
                        pc,
                        pair,
                        u32::from(self.moving[p]),
                    );
                    debug_assert!(GRAY);
                    self.stepped.insert(p);
                    self.finish_step(p, arrived, wmask, true);
                } else {
                    let pc: &[[u32; 5]; PAIR_WORDS] = self.c[w..w + PAIR_WORDS].try_into().unwrap();
                    encode_flat::<GRAY, false, 0>(&kmask, &rungs, image, w, pc, old, pair);
                }
            }
            kind => {
                let w = p * PAIR_WORDS;
                let mode = match kind {
                    Kind::Drive => MODE_DRIVE_DEEP,
                    Kind::Deepen if self.boosting.contains(p) => MODE_BOOST,
                    Kind::Deepen => MODE_HOLD,
                    Kind::Undo if self.deep.contains(p) => MODE_UNDO_DEEP,
                    Kind::Undo => MODE_UNDO_FLAT,
                    Kind::Clean | Kind::Stride => MODE_CLEAN,
                };
                if GRAY && mode == MODE_DRIVE_DEEP && !old && self.active.contains(p) && !self.stepped.contains(p) {
                    // Normal drive around deep pixels, stepped while its
                    // NEW codes are written; the commit then skips it.
                    let (kmask, rungs) = (self.kmask, if GRAY { self.band(p) } else { [0; 20] });
                    let pc: &mut [[u32; 5]; PAIR_WORDS] = (&mut self.c[w..w + PAIR_WORDS]).try_into().unwrap();
                    let black = self.ladder.black;
                    let (arrived, wmask) = if GRAY {
                        step_flat::<GRAY, true, false, 0, true>(
                            &kmask,
                            &rungs,
                            image,
                            w,
                            pc,
                            pair,
                            u32::from(self.moving[p]),
                        )
                    } else {
                        by_black!(false, black, K => step_flat::<false, true, REV, K, true>(&kmask, &rungs, image, w, pc, pair, u32::MAX))
                    };
                    self.stepped.insert(p);
                    self.finish_step(p, arrived, wmask, true);
                    if REV && !direct {
                        swap_rows(&tmp, dst);
                    }
                    return;
                }
                if GRAY && mode == MODE_BOOST && !old && !self.stepped.contains(p) {
                    // Step the pair while writing its NEW codes, as the
                    // commit would; the commit then skips it.
                    let pc: &mut [[u32; 5]; PAIR_WORDS] = (&mut self.c[w..w + PAIR_WORDS]).try_into().unwrap();
                    let (black, limit) = (self.ladder.black, charge_of(&self.klimit));
                    let (kmask, klimit) = (&self.kmask, &self.klimit);
                    let changed = by_limit!(false, black, limit, K, L => boost_gray::<true, K, L>(kmask, klimit, image, w, pc, pair));
                    self.stepped.insert(p);
                    self.finish_special(p, false, changed, &PairScan::default(), true);
                    if REV && !direct {
                        swap_rows(&tmp, dst);
                    }
                    return;
                }
                // Uniform codes (rows need no swapping).
                match mode {
                    // Only black pulses (NEW code 0).
                    MODE_BOOST | MODE_HOLD | MODE_UNDO_FLAT if old => {
                        dst.fill(0);
                        return;
                    }
                    MODE_HOLD => {
                        dst.fill(u32::MAX);
                        return;
                    }
                    _ => {}
                }
                if !GRAY {
                    // 1-bit: most special codes need no constants.
                    match mode {
                        MODE_UNDO_DEEP if old => {
                            let pc: &[[u32; 5]; PAIR_WORDS] = self.c[w..w + PAIR_WORDS].try_into().unwrap();
                            by_black!(false, self.ladder.black, K => undo_old::<K, REV>(&self.kmask, image, w, pc, pair));
                            return;
                        }
                        MODE_BOOST if !self.stepped.contains(p) => {
                            // Step the pair while writing its NEW codes,
                            // as the commit would; the commit then skips it.
                            let undo = kind == Kind::Undo;
                            let (changed, scan) = self.step_special::<REV, true>(image, p, mode, pair);
                            self.stepped.insert(p);
                            self.finish_special(p, undo, changed, &scan, true);
                            return;
                        }
                        _ => {}
                    }
                }
                let k = Consts::new(self.kmask, self.klimit, if GRAY { self.band(p) } else { [0; 20] });
                let pc: &[[u32; 5]; PAIR_WORDS] = self.c[w..w + PAIR_WORDS].try_into().unwrap();
                let black = self.ladder.black;
                match mode {
                    MODE_DRIVE_DEEP => {
                        by_black!(GRAY, black, K => encode_mode::<GRAY, REV, MODE_DRIVE_DEEP, K>(&k, image, w, pc, old, pair))
                    }
                    MODE_BOOST => encode_mode::<GRAY, REV, MODE_BOOST, 0>(&k, image, w, pc, old, pair),
                    MODE_HOLD => encode_mode::<GRAY, REV, MODE_HOLD, 0>(&k, image, w, pc, old, pair),
                    MODE_UNDO_DEEP => {
                        by_black!(GRAY, black, K => encode_mode::<GRAY, REV, MODE_UNDO_DEEP, K>(&k, image, w, pc, old, pair))
                    }
                    MODE_UNDO_FLAT => {
                        by_black!(GRAY, black, K => encode_mode::<GRAY, REV, MODE_UNDO_FLAT, K>(&k, image, w, pc, old, pair))
                    }
                    _ => encode_mode::<GRAY, REV, MODE_CLEAN, 0>(&k, image, w, pc, old, pair),
                }
            }
        }
        if REV && !direct {
            swap_rows(&tmp, dst);
        }
    }

    /// Step one half of 1-bit Drive pair `p` while encoding its codes into
    /// `out`: the white-target pixels with the OLD plane, the black-target
    /// ones with the NEW plane once the white half is done. `deep`: the pair
    /// may hold deep pixels. False if this pass steps nothing (the codes
    /// are then still to be written).
    #[inline(always)]
    fn drive_half<const REV: bool, const K: u8>(
        &mut self,
        image: &impl Image,
        p: usize,
        old: bool,
        deep: bool,
        out: &mut [u32; PAIR_WORDS],
    ) -> bool {
        // Lets the compiler drop the bounds checks of the set lookups below.
        assert!(p < PAIRS);
        if self.stepped.contains(p) || !self.active.contains(p) {
            return false;
        }
        let w = p * PAIR_WORDS;
        let kmask = &self.kmask;
        let pc: &mut [[u32; 5]; PAIR_WORDS] = (&mut self.c[w..w + PAIR_WORDS]).try_into().unwrap();
        if old {
            if self.stepped_old.contains(p) {
                return false;
            }
            let (arrived, wmask) = if deep && self.undoing.contains(p) {
                drive_white::<REV, K, true>(kmask, image, w, pc, out)
            } else {
                // No white pixel is deep (`undoing` is exact): plain drive.
                // Independent of the black rung.
                drive_white::<REV, 0, false>(kmask, image, w, pc, out)
            };
            self.stepped_old.insert(p);
            self.finish_half(p, arrived != 0, wmask, true);
        } else {
            if !self.stepped_old.contains(p) {
                return false;
            }
            let (arrived, wmask) = if deep {
                drive_black::<REV, true, K, true, false>(kmask, image, w, pc, out)
            } else {
                drive_black::<REV, true, K, false, false>(kmask, image, w, pc, out)
            };
            self.stepped.insert(p);
            self.finish_half(p, arrived != 0, wmask, false);
        }
        true
    }

    /// [`drive_half`](Self::drive_half) for a 1-bit Undo pair `p` with deep
    /// pixels.
    #[inline(always)]
    fn undo_half<const REV: bool, const K: u8>(
        &mut self,
        image: &impl Image,
        p: usize,
        old: bool,
        deep: bool,
        out: &mut [u32; PAIR_WORDS],
    ) -> bool {
        // Lets the compiler drop the bounds checks of the set lookups below.
        assert!(p < PAIRS);
        if self.stepped.contains(p)
            || !(self.undoing.contains(p) || self.active.contains(p) || self.stepped_old.contains(p))
        {
            return false;
        }
        let w = p * PAIR_WORDS;
        let kmask = &self.kmask;
        let pc: &mut [[u32; 5]; PAIR_WORDS] = (&mut self.c[w..w + PAIR_WORDS]).try_into().unwrap();
        if !deep {
            // No deep pixels: only black pulses (OLD codes 0), stepped in
            // one go with the NEW codes.
            if old {
                out.fill(0);
                return true;
            }
            let (arrived, wmask) = drive_black::<REV, true, K, false, true>(kmask, image, w, pc, out);
            self.stepped.insert(p);
            self.finish_undo_white(p, &UndoWhite::default(), true);
            self.finish_undo_black(p, arrived, 0, wmask, true);
            return true;
        }
        if old {
            if self.stepped_old.contains(p) {
                return false;
            }
            let acc = if self.undoing.contains(p) {
                undo_white::<REV, K>(kmask, image, w, pc, out)
            } else {
                // No white pixel is deep (`undoing` is exact): nothing gives
                // boosts back.
                UndoWhite { moving: white_moving(image, w, pc, out), ..UndoWhite::default() }
            };
            self.stepped_old.insert(p);
            self.finish_undo_white(p, &acc, true);
        } else {
            if !self.stepped_old.contains(p) {
                return false;
            }
            let (changed, deep, moving) = undo_black::<REV, true, K>(kmask, image, w, pc, out);
            self.stepped.insert(p);
            self.finish_undo_black(p, changed, deep, moving, true);
        }
        true
    }

    /// Book-keeping after one half of a drive step of pair `p`: the white
    /// half (`first`) sets the moving columns, the black half adds its own
    /// and decides whether the pair stays active.
    #[inline(always)]
    fn finish_half(&mut self, p: usize, arrived: bool, wmask: u32, first: bool) {
        if arrived {
            self.stepped_rewrite.insert(p);
        }
        if first {
            self.moving[p] = wmask as u16;
        } else {
            let both = self.moving[p] | wmask as u16;
            self.moving[p] = both;
            self.active.set(p, both != 0);
        }
    }

    /// Book-keeping after the white half of an undo step of pair `p`.
    #[inline(always)]
    fn finish_undo_white(&mut self, p: usize, acc: &UndoWhite, early: bool) {
        if acc.changed != 0 {
            if early {
                self.stepped_rewrite.insert(p);
            } else {
                self.rewrite.insert(p);
            }
        }
        if acc.changed != 0 && acc.undo == 0 {
            // The pair's deep pixels gave all their boosts back.
            self.motion = self.motion.saturating_add(UNDO_MOTION);
        }
        self.undoing.set(p, acc.undo != 0);
        self.half_deep.set(p, acc.undo != 0);
        self.moving[p] = acc.moving as u16;
    }

    /// Book-keeping after the black half of an undo step of pair `p`
    /// (`early`: while encoding, before the commit).
    #[inline(always)]
    fn finish_undo_black(&mut self, p: usize, changed: u32, deep: u32, moving: u32, early: bool) {
        if changed != 0 {
            if early {
                self.stepped_rewrite.insert(p);
            } else {
                self.rewrite.insert(p);
            }
        }
        self.deep.set(p, deep != 0 || self.half_deep.contains(p));
        // Pixels that gave everything back continue with normal drive.
        let both = self.moving[p] | moving as u16;
        self.moving[p] = both;
        self.active.set(p, both != 0);
    }

    /// Account the planned refresh as executed: step the charges. Call once
    /// the refresh has been started. Returns the number of row pairs driven,
    /// boosted or undone.
    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    pub fn commit(&mut self, image: &impl Image) -> u32 {
        // Every refresh steps and classifies the pairs it pulses.
        self.unverified = PairSet::EMPTY;
        self.rewrite = self.stepped_rewrite;
        self.stepped_rewrite = PairSet::EMPTY;
        let n = match (self.kind, image.has_gray()) {
            (Kind::Drive, true) => {
                let n = self.commit_drive::<true>(image);
                self.motion = self.motion.saturating_add(n);
                n
            }
            (Kind::Drive, false) => {
                let n = self.commit_drive::<false>(&Mono(image.planes().0));
                self.motion = self.motion.saturating_add(n);
                n
            }
            (Kind::Deepen, true) => self.commit_boost::<true, false>(image),
            (Kind::Deepen, false) => self.commit_boost::<false, false>(&Mono(image.planes().0)),
            (Kind::Undo, true) => self.commit_boost::<true, true>(image),
            (Kind::Undo, false) => self.commit_boost::<false, true>(&Mono(image.planes().0)),
            (Kind::Stride, _) => return self.commit_stride(&Mono(image.planes().0)),
            (Kind::Clean, _) => {
                self.kind = Kind::Drive;
                return 0;
            }
        };
        if self.kind == Kind::Drive && !self.giving.is_empty() {
            self.step_givers(image);
        }
        n
    }

    /// Deepen (`UNDO = false`): one boost for the boostable pixels. Undo:
    /// one boost back for undoing pixels and one pulse up for pixels below
    /// their target.
    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    fn commit_boost<const GRAY: bool, const UNDO: bool>(&mut self, image: &impl Image) -> u32 {
        let mut set = if UNDO { self.undoing } else { self.boosting };
        if UNDO {
            set.union(&self.active);
            set.union(&self.stepped_old);
        }
        // Pairs stepped while their codes were encoded are done.
        let mut n = self.stepped.len() as u32;
        set.subtract(&self.stepped);
        self.stepped = PairSet::EMPTY;
        let half = core::mem::replace(&mut self.stepped_old, PairSet::EMPTY);
        n += set.len() as u32;
        for p in set.iter() {
            if !GRAY || !self.gray.contains(p) {
                self.commit_boost_mono::<UNDO>(&Mono(image.planes().0), p, half.contains(p));
                continue;
            }
            let k = Consts::new(self.kmask, self.klimit, self.band(p));
            let pc: &mut [[u32; 5]; PAIR_WORDS] =
                (&mut self.c[p * PAIR_WORDS..(p + 1) * PAIR_WORDS]).try_into().unwrap();
            let (changed, scan) = match (UNDO, self.deep.contains(p)) {
                (false, _) => {
                    let (black, limit) = (self.ladder.black, charge_of(&k.klimit));
                    let changed = by_limit!(false, black, limit, K, L => boost_gray::<false, K, L>(&k.kmask, &k.klimit, image, p * PAIR_WORDS, pc, &mut [0; PAIR_WORDS]));
                    (changed, PairScan::default())
                }
                (true, true) => commit_gray::<MODE_UNDO_DEEP>(&k, image, p * PAIR_WORDS, pc),
                (true, false) => commit_gray::<MODE_UNDO_FLAT>(&k, image, p * PAIR_WORDS, pc),
            };
            self.finish_special(p, UNDO, changed, &scan, false);
        }
        n
    }

    /// [`commit_boost`](Self::commit_boost) for 1-bit pair `p` (or a gray
    /// image's pair without gray pixels). `half`: its white half was stepped
    /// with the OLD codes.
    #[inline(never)]
    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    fn commit_boost_mono<const UNDO: bool>(&mut self, image: &Mono, p: usize, half: bool) {
        let w = p * PAIR_WORDS;
        let (kmask, black) = (self.kmask, self.ladder.black);
        if half {
            // White half stepped with the OLD codes: the black half.
            let pc: &mut [[u32; 5]; PAIR_WORDS] = (&mut self.c[w..w + PAIR_WORDS]).try_into().unwrap();
            let out = &mut [0; PAIR_WORDS];
            let (changed, deep, moving) =
                by_black!(false, black, K => undo_black::<false, false, K>(&kmask, image, w, pc, out));
            self.finish_undo_black(p, changed, deep, moving, false);
            return;
        }
        if UNDO && self.deep.contains(p) {
            // Both halves of the undo step, as the plane passes do.
            let pc: &mut [[u32; 5]; PAIR_WORDS] = (&mut self.c[w..w + PAIR_WORDS]).try_into().unwrap();
            let out = &mut [0; PAIR_WORDS];
            let acc = if self.undoing.contains(p) {
                by_black!(false, black, K => undo_white::<false, K>(&kmask, image, w, pc, out))
            } else {
                UndoWhite { moving: white_moving(image, w, pc, out), ..UndoWhite::default() }
            };
            let (changed, deep, moving) =
                by_black!(false, black, K => undo_black::<false, false, K>(&kmask, image, w, pc, out));
            self.finish_undo_white(p, &acc, false);
            self.finish_undo_black(p, changed, deep, moving, false);
            return;
        }
        if UNDO {
            // No deep pixels: black pulses only.
            let pc: &mut [[u32; 5]; PAIR_WORDS] = (&mut self.c[w..w + PAIR_WORDS]).try_into().unwrap();
            let out = &mut [0; PAIR_WORDS];
            let (arrived, wmask) =
                by_black!(false, black, K => drive_black::<false, false, K, false, true>(&kmask, image, w, pc, out));
            self.finish_undo_white(p, &UndoWhite::default(), false);
            self.finish_undo_black(p, arrived, 0, wmask, false);
            return;
        }
        let (changed, scan) = self.step_special::<false, false>(image, p, MODE_BOOST, &mut [0; PAIR_WORDS]);
        self.finish_special(p, false, changed, &scan, false);
    }

    /// Step 1-bit pair `p` under special mode `mode` ([`MODE_BOOST`],
    /// [`MODE_UNDO_DEEP`] or [`MODE_UNDO_FLAT`]); with `NEW`, also write its
    /// NEW codes into `out` (rows swapped with `REV`).
    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    fn step_special<const REV: bool, const NEW: bool>(
        &mut self,
        image: &impl Image,
        p: usize,
        mode: u8,
        out: &mut [u32; PAIR_WORDS],
    ) -> (bool, PairScan) {
        let (black, limit) = (self.ladder.black, charge_of(&self.klimit));
        let (kmask, klimit) = (&self.kmask, &self.klimit);
        let w0 = p * PAIR_WORDS;
        let pc: &mut [[u32; 5]; PAIR_WORDS] = (&mut self.c[w0..w0 + PAIR_WORDS]).try_into().unwrap();
        // Undo pairs: fused with encoding they take two halves
        // (`undo_half`); the commit steps deep ones whole here, flat ones
        // with `drive_black`.
        if mode == MODE_BOOST || NEW {
            debug_assert_eq!(mode, MODE_BOOST);
            by_limit!(false, black, limit, K, L => step_mode::<MODE_BOOST, K, L, NEW, REV>(kmask, klimit, image, w0, pc, out))
        } else {
            debug_assert_eq!(mode, MODE_UNDO_DEEP);
            by_black!(false, black, K => step_mode::<MODE_UNDO_DEEP, K, 0, false, false>(kmask, klimit, image, w0, pc, out))
        }
    }

    /// Book-keeping after pair `p` was stepped by a Deepen or (`undo`) Undo
    /// refresh. `early`: stepped while encoding, before the commit.
    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    fn finish_special(&mut self, p: usize, undo: bool, changed: bool, scan: &PairScan, early: bool) {
        if undo {
            if scan.undid && !scan.undo {
                // The pair's deep pixels gave all their boosts back.
                self.motion = self.motion.saturating_add(UNDO_MOTION);
            }
            // Pixels that gave everything back continue with normal drive.
            self.active.set(p, scan.moving != 0);
            self.moving[p] = scan.moving as u16;
            self.undoing.set(p, scan.undo);
            self.deep.set(p, scan.deep);
        } else {
            self.deep.insert(p);
        }
        if changed {
            if early {
                self.stepped_rewrite.insert(p);
            } else {
                self.rewrite.insert(p);
            }
        }
    }

    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    fn commit_drive<const GRAY: bool>(&mut self, image: &impl Image) -> u32 {
        // Pairs stepped while their codes were encoded are done.
        let mut driven = self.stepped.len() as u32;
        let mut todo = self.active;
        todo.union(&self.stepped_old);
        todo.subtract(&self.stepped);
        for p in todo.iter() {
            if !GRAY || !self.gray.contains(p) {
                driven += self.commit_drive_mono(&Mono(image.planes().0), p);
                continue;
            }
            if !self.active.contains(p) {
                continue;
            }
            driven += 1;
            let w = p * PAIR_WORDS;
            let (kmask, rungs, black) = (self.kmask, self.band(p), self.ladder.black);
            // Gray steps only the words still moving.
            let words = u32::from(self.moving[p]);
            let pc: &mut [[u32; 5]; PAIR_WORDS] = (&mut self.c[w..w + PAIR_WORDS]).try_into().unwrap();
            let (arrived, wmask) = if self.deep.contains(p) {
                // Deep pixels hold; the rest is driven as usual.
                by_black!(GRAY, black, K => step_flat::<GRAY, false, false, K, true>(&kmask, &rungs, image, w, pc, &mut [0; PAIR_WORDS], words))
            } else {
                by_black!(GRAY, black, K => step_flat::<GRAY, false, false, K, false>(&kmask, &rungs, image, w, pc, &mut [0; PAIR_WORDS], words))
            };
            self.finish_step(p, arrived, wmask, false);
        }
        self.stepped = PairSet::EMPTY;
        self.stepped_old = PairSet::EMPTY;
        driven
    }

    /// [`commit_drive`](Self::commit_drive) for 1-bit pair `p` (or a gray
    /// image's pair without gray pixels); returns 1 if it was driven.
    #[inline(never)]
    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    fn commit_drive_mono(&mut self, image: &Mono, p: usize) -> u32 {
        let w = p * PAIR_WORDS;
        let (kmask, black) = (self.kmask, self.ladder.black);
        if self.stepped_old.contains(p) {
            // White half stepped with the OLD codes: the black half.
            let pc: &mut [[u32; 5]; PAIR_WORDS] = (&mut self.c[w..w + PAIR_WORDS]).try_into().unwrap();
            let out = &mut [0; PAIR_WORDS];
            let (arrived, wmask) = if self.deep.contains(p) {
                by_black!(false, black, K => drive_black::<false, false, K, true, false>(&kmask, image, w, pc, out))
            } else {
                by_black!(false, black, K => drive_black::<false, false, K, false, false>(&kmask, image, w, pc, out))
            };
            if arrived != 0 {
                self.rewrite.insert(p);
            }
            let both = self.moving[p] | wmask as u16;
            self.moving[p] = both;
            self.active.set(p, both != 0);
            return 1;
        }
        if !self.active.contains(p) {
            return 0;
        }
        let pc: &mut [[u32; 5]; PAIR_WORDS] = (&mut self.c[w..w + PAIR_WORDS]).try_into().unwrap();
        let (arrived, wmask) = if self.deep.contains(p) {
            // Deep pixels hold; the rest is driven as usual.
            by_black!(false, black, K => step_flat::<false, false, false, K, true>(&kmask, &[0; 20], image, w, pc, &mut [0; PAIR_WORDS], u32::MAX))
        } else {
            // Hot path.
            by_black!(false, black, K => step_flat::<false, false, false, K, false>(&kmask, &[0; 20], image, w, pc, &mut [0; PAIR_WORDS], u32::MAX))
        };
        self.finish_step(p, arrived, wmask, false);
        1
    }

    /// Bookkeeping after a normal-drive step of pair `p`: pairs with
    /// arrived pixels need new codes; the driven columns shrink.
    #[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
    fn finish_step(&mut self, p: usize, arrived: u32, wmask: u32, early: bool) {
        if arrived != 0 {
            if early {
                self.stepped_rewrite.insert(p);
            } else {
                self.rewrite.insert(p);
            }
        }
        self.active.set(p, wmask != 0);
        self.moving[p] = wmask as u16;
    }
}

/// Whether row pair `p` of `image` holds gray pixels.
#[inline(always)]
fn pair_has_gray(image: &impl Image, p: usize) -> bool {
    let r = p * PAIR_WORDS..(p + 1) * PAIR_WORDS;
    let (hi, lo) = image.planes();
    // Word by word, unrolled: a slice comparison becomes a byte-wise
    // memcmp, and a branch-free OR over the pair crashes the Xtensa
    // compiler.
    let (h, l): (&[u32; PAIR_WORDS], &[u32; PAIR_WORDS]) =
        (hi[r.clone()].try_into().unwrap(), lo[r].try_into().unwrap());
    unroll15!(i => {
        if h[i] != l[i] {
            return true;
        }
    });
    false
}

/// Normal-drive codes of one row pair without deep pixels. Kept out of
/// line so that its few live values stay in registers (the Xtensa core has
/// 16 visible registers; inlined into the general loop everything spills).
#[inline(never)]
#[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
fn encode_flat<const GRAY: bool, const REV: bool, const K: u8>(
    kmask: &[u32; 5],
    rungs: &[u32; 20],
    image: &impl Image,
    w0: usize,
    c: &[[u32; 5]; PAIR_WORDS],
    old: bool,
    out: &mut [u32; PAIR_WORDS],
) {
    // One bounds check for the pair instead of one per word.
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    if GRAY {
        for (i, ci) in c.iter().enumerate() {
            let (hi, lo) = image.levels(w0 + i);
            let code = if hi == lo {
                // Black and white only: the 1-bit codes below.
                if old { hi & nonzero(ci) } else { hi | eq_planes(ci, kmask) }
            } else {
                let (up, down) = cmp(ci, &target_with(rungs, hi, lo));
                if old { down } else { !up }
            };
            put::<REV>(out, i, code);
        }
    } else if old {
        // White drive: white target, charge above zero.
        unroll15!(i => {
            let (hi, _) = image.levels(w0 + i);
            put::<REV>(out, i, hi & nonzero(&c[i]));
        });
    } else {
        // NEW = 0 for black drive: black target, charge not at black.
        let k = if K == 0 { *kmask } else { planes_of(K) };
        unroll15!(i => {
            let (hi, _) = image.levels(w0 + i);
            put::<REV>(out, i, hi | eq_planes(&c[i], &k));
        });
    }
}

/// Per-pair coding of the refreshes off the 1-bit hot path (const generic
/// `M` of [`encode_mode`], [`commit_gray`] and [`step_mode`]).
const MODE_DRIVE_DEEP: u8 = 0;
/// Deepen refresh, pair being boosted.
const MODE_BOOST: u8 = 1;
/// Deepen refresh, pair not boosted: everything holds.
const MODE_HOLD: u8 = 2;
/// Undo refresh, pair with deep pixels.
const MODE_UNDO_DEEP: u8 = 3;
/// Undo refresh, pair without deep pixels.
const MODE_UNDO_FLAT: u8 = 4;
/// Clean refresh.
const MODE_CLEAN: u8 = 5;

/// Loop invariants of a pair: black rung, boost limit and band rungs, and
/// the charges next to black and to the limit.
struct Consts {
    kmask: [u32; 5],
    klimit: [u32; 5],
    rungs: [u32; 20],
    /// Black − 1, black + 1, limit − 1.
    kminus: [u32; 5],
    kplus: [u32; 5],
}

impl Consts {
    #[inline(always)]
    fn new(kmask: [u32; 5], klimit: [u32; 5], rungs: [u32; 20]) -> Self {
        let mut kminus = kmask;
        step(&mut kminus, 0, u32::MAX);
        let mut kplus = kmask;
        step(&mut kplus, u32::MAX, 0);
        Self { kmask, klimit, rungs, kminus, kplus }
    }
}

/// Motion ([`Engine::clean_after`]) counted for each row pair whose deep
/// pixels have given all their boosts back. With 10 V rails a black page
/// turned white leaves a ghost of about 0.6 % of the black-to-white span,
/// and 8 shakes overshoot it by 1 % the other way, so a page change counts
/// little: about 8,000 with its drive, a clean every six to eight changes.
pub const UNDO_MOTION: u32 = 48;

/// Black rung the 1-bit kernels are compiled for: the 30 FPS preset's. Any
/// other rung uses the generic instances (`K` = 0), which read the planes
/// from memory, run from flash even with the `iram` feature, and are left
/// out without the feature `any-rate`: they are a
/// few times slower, and slower frame rates have the time. With the rung
/// known at compile time, comparing a charge against black folds to a few
/// instructions per bit-plane.
const HOT_BLACK: u8 = 20;

/// Planes of black, black − 1 and black + 1 for instance `K`.
#[inline(always)]
fn black_planes<const K: u8>(k: &Consts) -> ([u32; 5], [u32; 5], [u32; 5]) {
    if K == 0 {
        (k.kmask, k.kminus, k.kplus)
    } else {
        (planes_of(K), planes_of(K.wrapping_sub(1)), planes_of(K.wrapping_add(1)))
    }
}

/// Evaluate `$e` with the const `$k` set to the black rung `$black` if it
/// is [`HOT_BLACK`] and the image is 1-bit, else to 0.
macro_rules! by_black {
    ($gray:expr, $black:expr, $k:ident => $e:expr) => {
        // Without `any-rate` no engine has another rung, see `Ladder::runs`.
        if $gray || cfg!(feature = "any-rate") && $black != HOT_BLACK {
            const $k: u8 = 0;
            $e
        } else {
            const $k: u8 = HOT_BLACK;
            $e
        }
    };
}
use by_black;

/// Boost limit (charge) the 1-bit deepening kernels are compiled for: the
/// 30 FPS preset's black rung plus its 8 boosts.
const HOT_LIMIT: u8 = 28;

/// Evaluate `$e` with the consts `$k` and `$l` set to the black rung and
/// the boost limit if they are the 30 FPS preset's (see [`HOT_LIMIT`]) and
/// the image is 1-bit, else both to 0 (generic).
macro_rules! by_limit {
    ($gray:expr, $black:expr, $limit:expr, $k:ident, $l:ident => $e:expr) => {
        if !$gray && ($black, $limit) == (HOT_BLACK, HOT_LIMIT) {
            const $k: u8 = HOT_BLACK;
            const $l: u8 = HOT_LIMIT;
            $e
        } else {
            const $k: u8 = 0;
            const $l: u8 = 0;
            $e
        }
    };
}
use by_limit;

/// The charge whose bit-planes are `k` (each all ones or all zeros).
fn charge_of(k: &[u32; 5]) -> u8 {
    (0..5).map(|j| u8::from(k[j] != 0) << j).sum()
}

/// `(black, white)` drive of one word under mode `M`: pixels pulsed toward
/// black and pixels pulsed (or boost-undone) toward white.
#[inline(always)]
fn mode_codes<const GRAY: bool, const M: u8, const K: u8>(k: &Consts, c: &[u32; 5], hi: u32, lo: u32) -> (u32, u32) {
    let (kmask, _, _) = black_planes::<K>(k);
    match M {
        MODE_DRIVE_DEEP => {
            let (up, down, _) = dir_deep::<GRAY>(&kmask, &k.rungs, c, hi, lo);
            (up, down)
        }
        MODE_BOOST => {
            let (below, _) = cmp(c, &k.kmask);
            let (under_limit, _) = cmp(c, &k.klimit);
            (black_target::<GRAY>(hi, lo) & !below & under_limit, 0)
        }
        MODE_HOLD => (0, 0),
        MODE_UNDO_DEEP => {
            let (up, _, undo) = dir_deep::<GRAY>(&kmask, &k.rungs, c, hi, lo);
            (up, undo)
        }
        MODE_UNDO_FLAT => (dir_flat::<GRAY>(&kmask, &k.rungs, c, hi, lo).0, 0),
        _ => (0, if GRAY { hi & lo } else { hi } & !nonzero(c)),
    }
}

/// Codes of one row pair under mode `M` (rows swapped with `REV`; gray
/// images are always written unswapped).
#[inline(never)]
fn encode_mode<const GRAY: bool, const REV: bool, const M: u8, const K: u8>(
    k: &Consts,
    image: &impl Image,
    w0: usize,
    c: &[[u32; 5]; PAIR_WORDS],
    old: bool,
    out: &mut [u32; PAIR_WORDS],
) {
    // One bounds check for the pair instead of one per word.
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    if GRAY {
        for (i, ci) in c.iter().enumerate() {
            let (hi, lo) = image.levels(w0 + i);
            if M == MODE_BOOST && black_target::<true>(hi, lo) == 0 {
                // No black target: every pixel holds.
                put::<false>(out, i, if old { 0 } else { u32::MAX });
                continue;
            }
            // Black and white only: the 1-bit codes (the same, cheaper).
            let (black, white) = if hi == lo {
                mode_codes::<false, M, 0>(k, ci, hi, hi)
            } else {
                mode_codes::<true, M, 0>(k, ci, hi, lo)
            };
            put::<false>(out, i, if old { white } else { !black });
        }
    } else if old {
        unroll15!(i => {
            let (hi, lo) = image.levels(w0 + i);
            put::<REV>(out, i, mode_codes::<false, M, K>(k, &c[i], hi, lo).1);
        });
    } else {
        unroll15!(i => {
            let (hi, lo) = image.levels(w0 + i);
            put::<REV>(out, i, !mode_codes::<false, M, K>(k, &c[i], hi, lo).0);
        });
    }
}

/// Account a boost (`M` = [`MODE_BOOST`]) or undo refresh of one row pair
/// of a greyscale image: returns whether any pixel's codes changed, and the
/// pair's state after the step (as [`Engine::scan_pair`] would find it).
/// 1-bit images use [`step_mode`].
#[inline(never)]
fn commit_gray<const M: u8>(
    k: &Consts,
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
) -> (bool, PairScan) {
    // One bounds check for the pair instead of one per word.
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    debug_assert_ne!(M, MODE_BOOST, "boost_gray steps boosts");
    let mut scan = PairScan::default();
    {
        let mut changed = false;
        for (i, slot) in c.iter_mut().enumerate() {
            let (hi, lo) = image.levels(w0 + i);
            // Black and white only: the 1-bit codes and directions (the
            // same, cheaper where the gray target is needed).
            let bw = hi == lo;
            let codes = |v: &[u32; 5]| {
                if bw { mode_codes::<false, M, 0>(k, v, hi, hi) } else { mode_codes::<true, M, 0>(k, v, hi, lo) }
            };
            let mut v = *slot;
            let before = codes(&v);
            if M == MODE_UNDO_DEEP {
                scan.undid |= before.1 != 0;
            }
            if before.0 | before.1 != 0 {
                step(&mut v, before.0, before.1);
                *slot = v;
                changed |= codes(&v) != before;
            }
            if M != MODE_BOOST {
                let (up, down, undo) = if bw {
                    dir_deep::<false>(&k.kmask, &k.rungs, &v, hi, hi)
                } else {
                    dir_deep::<true>(&k.kmask, &k.rungs, &v, hi, lo)
                };
                let (_, above) = cmp(&v, &k.kmask);
                scan.undo |= undo != 0;
                scan.deep |= above != 0;
                scan.moving |= any_bit(up | down) << i;
            }
        }
        (changed, scan)
    }
}

/// One boost for a gray row pair: settled black pixels from black `K` up
/// to below the limit `L` (0, 0: `kmask`, `klimit`) step up. Returns
/// whether any reached the limit (its codes change). With `NEW`, also
/// writes the pair's NEW codes (taken before the step, rows unswapped) into
/// `out`.
#[inline(never)]
fn boost_gray<const NEW: bool, const K: u8, const L: u8>(
    kmask: &[u32; 5],
    klimit: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> bool {
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    let (kmask, klimit) = &if K == 0 { (*kmask, *klimit) } else { (planes_of(K), planes_of(L)) };
    let mut changed = 0;
    for (i, slot) in c.iter_mut().enumerate() {
        let (hi, lo) = image.levels(w0 + i);
        let black = black_target::<true>(hi, lo);
        let mut up = 0;
        if black != 0 {
            let mut v = *slot;
            up = black & !cmp(&v, kmask).0 & cmp(&v, klimit).0;
            if up != 0 {
                step(&mut v, up, 0);
                *slot = v;
                changed |= up & !cmp(&v, klimit).0;
            }
        }
        if NEW {
            put::<false>(out, i, !up);
        }
    }
    changed != 0
}

/// The 1-bit counterpart of [`commit_gray`]: step a row pair under special mode
/// `M` with black rung `K` and boost limit `L` (0: read from `kmask` and
/// `klimit`); with `NEW`, also write its NEW codes into `out` (rows swapped
/// with `REV`). The state after the step follows from the state before it
/// and whether each stepped pixel was one step from a boundary.
#[inline(never)]
#[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
fn step_mode<const M: u8, const K: u8, const L: u8, const NEW: bool, const REV: bool>(
    kmask: &[u32; 5],
    klimit: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> (bool, PairScan) {
    // The generic 1-bit instance (a black rung no preset uses) runs from
    // flash: IRAM holds only the instances that are used every frame.
    if K == 0 {
        return step_mode_flash::<M, K, L, NEW, REV>(kmask, klimit, image, w0, c, out);
    }
    step_mode_body::<M, K, L, NEW, REV>(kmask, klimit, image, w0, c, out)
}

/// [`step_mode`] for the generic 1-bit instance, kept out of IRAM.
#[inline(never)]
fn step_mode_flash<const M: u8, const K: u8, const L: u8, const NEW: bool, const REV: bool>(
    kmask: &[u32; 5],
    klimit: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> (bool, PairScan) {
    step_mode_body::<M, K, L, NEW, REV>(kmask, klimit, image, w0, c, out)
}

#[inline(always)]
fn step_mode_body<const M: u8, const K: u8, const L: u8, const NEW: bool, const REV: bool>(
    kmask: &[u32; 5],
    klimit: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> (bool, PairScan) {
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    let mut scan = PairScan::default();
    let pl = Planes::new::<K, L>(kmask, klimit);
    if M == MODE_UNDO_DEEP && (0..PAIR_WORDS).all(|i| image.levels(w0 + i).0 == u32::MAX) {
        // The common undo: a whole pair turning white. Deep pixels give a
        // boost back, nothing is pulsed black; no per-word target branches.
        let (mut changed, mut undo) = (0u32, 0u32);
        for (slot, flags) in c.iter_mut().zip(out.iter_mut()) {
            let mut v = *slot;
            let (_, above) = cmp(&v, &pl.kmask);
            // Still deep after the step: more boosts to give back (`above`
            // guards black = 31, where black + 1 wraps to 0).
            let deep = cmp(&v, &pl.kplus).1 & above;
            let nz = nonzero(&v);
            step_down(&mut v, above);
            *slot = v;
            changed |= above & !deep;
            undo |= deep;
            // The rest of the nonzero pixels continue with normal drive
            // (parked in `out` to keep registers free).
            *flags = nz & !deep;
        }
        let mut moving = 0;
        for (i, flags) in out.iter_mut().enumerate() {
            moving |= any_bit(*flags) << i;
            *flags = u32::MAX;
        }
        scan.undo = undo != 0;
        scan.deep = undo != 0;
        scan.moving = moving;
        // Some pixel gave a boost back: it either left deep or stays deep.
        scan.undid = changed | undo != 0;
        return (changed != 0, scan);
    }
    let mut acc = Acc::default();
    if NEW {
        // Fused with encoding: unrolled for the constant-index row swap.
        unroll15!(i => {
            let (hi, _) = image.levels(w0 + i);
            let black = special_word::<M>(&pl, hi, &mut c[i], &mut acc, i);
            put::<REV>(out, i, !black);
        });
    } else {
        // A rolled loop: unrolled, the scheduler interleaves words and spills.
        for (i, slot) in c.iter_mut().enumerate() {
            let (hi, _) = image.levels(w0 + i);
            special_word::<M>(&pl, hi, slot, &mut acc, i);
        }
    }
    scan.undo = acc.undo_any != 0;
    scan.deep = acc.deep_any != 0;
    scan.moving = acc.moving;
    scan.undid = acc.undid != 0;
    (acc.changed != 0, scan)
}

/// Bit-planes of the charges a special 1-bit refresh compares against:
/// black, black − 1, black + 1, the boost limit and limit − 1.
struct Planes {
    kmask: [u32; 5],
    kminus: [u32; 5],
    kplus: [u32; 5],
    klimit: [u32; 5],
    lminus: [u32; 5],
}

impl Planes {
    /// Constants for black rung `K` and limit `L` (0: from the planes).
    #[inline(always)]
    fn new<const K: u8, const L: u8>(kmask: &[u32; 5], klimit: &[u32; 5]) -> Self {
        let (kmask, kminus, kplus) = if K == 0 {
            let (mut minus, mut plus) = (*kmask, *kmask);
            step(&mut minus, 0, u32::MAX);
            step(&mut plus, u32::MAX, 0);
            (*kmask, minus, plus)
        } else {
            (planes_of(K), planes_of(K.wrapping_sub(1)), planes_of(K.wrapping_add(1)))
        };
        let (klimit, lminus) = if L == 0 {
            let mut minus = *klimit;
            step(&mut minus, 0, u32::MAX);
            (*klimit, minus)
        } else {
            (planes_of(L), planes_of(L.wrapping_sub(1)))
        };
        Self { kmask, kminus, kplus, klimit, lminus }
    }
}

/// White half of a 1-bit drive step, fused with the OLD plane: white-target
/// pixels that are not deep (with `DEEP`, those above black `K` hold) step
/// down, and their OLD codes (white drive) go to `out`. Black-target pixels
/// are left to [`drive_black`], so each plane pass steps its own pixels.
/// Returns `(arrived, wmask)` of the white pixels.
#[inline(never)]
#[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
fn drive_white<const REV: bool, const K: u8, const DEEP: bool>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> (u32, u32) {
    // The generic instance (a black rung no preset uses) runs from flash.
    if DEEP && K == 0 {
        return drive_white_flash::<REV, K, DEEP>(kmask, image, w0, c, out);
    }
    drive_white_body::<REV, K, DEEP>(kmask, image, w0, c, out)
}

/// [`drive_white`] for the generic instance, kept out of IRAM.
#[inline(never)]
fn drive_white_flash<const REV: bool, const K: u8, const DEEP: bool>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> (u32, u32) {
    drive_white_body::<REV, K, DEEP>(kmask, image, w0, c, out)
}

#[inline(always)]
fn drive_white_body<const REV: bool, const K: u8, const DEEP: bool>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> (u32, u32) {
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    let k = if K == 0 { *kmask } else { planes_of(K) };
    let (mut arrived, mut wmask) = (0u32, 0u32);
    unroll15!(i => {
        let (hi, _) = image.levels(w0 + i);
        let mut dec = 0;
        if hi != 0 {
            let mut v = c[i];
            let upper = v[1] | v[2] | v[3] | v[4];
            dec = hi & (upper | v[0]);
            if DEEP {
                dec &= !cmp(&v, &k).1;
            }
            if dec != 0 {
                // Pixels at charge 1 arrive.
                let last = dec & !upper;
                if dec & !v[0] == 0 {
                    // Every stepped pixel is odd: no borrow past bit 0.
                    v[0] ^= dec;
                } else {
                    step_down(&mut v, dec);
                }
                c[i] = v;
                arrived |= last;
                wmask |= any_bit(dec & !last) << i;
            }
        }
        put::<REV>(out, i, dec);
    });
    (arrived, wmask)
}

/// Black half of a 1-bit drive step (see [`drive_white`]): black-target
/// pixels below black `K` step up (with `DEEP`, deep pixels hold); with
/// `OUT`, their NEW codes go to `out`. Returns `(arrived, wmask)` of the
/// black pixels. With `WM` (an undo step of a pair without deep pixels,
/// whose white pixels hold), `wmask` also has the words whose nonzero white
/// pixels move with normal drive.
#[inline(never)]
#[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
fn drive_black<const REV: bool, const OUT: bool, const K: u8, const DEEP: bool, const WM: bool>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> (u32, u32) {
    // The generic instance (a black rung no preset uses) runs from flash.
    if K == 0 {
        return drive_black_flash::<REV, OUT, K, DEEP, WM>(kmask, image, w0, c, out);
    }
    drive_black_body::<REV, OUT, K, DEEP, WM>(kmask, image, w0, c, out)
}

/// [`drive_black`] for the generic instance, kept out of IRAM.
#[inline(never)]
fn drive_black_flash<const REV: bool, const OUT: bool, const K: u8, const DEEP: bool, const WM: bool>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> (u32, u32) {
    drive_black_body::<REV, OUT, K, DEEP, WM>(kmask, image, w0, c, out)
}

#[inline(always)]
fn drive_black_body<const REV: bool, const OUT: bool, const K: u8, const DEEP: bool, const WM: bool>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> (u32, u32) {
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    let (k, below) =
        if K == 0 { (*kmask, planes_minus_one(kmask)) } else { (planes_of(K), planes_of(K.wrapping_sub(1))) };
    let (mut arrived, mut wmask) = (0u32, 0u32);
    unroll15!(i => {
        let (hi, _) = image.levels(w0 + i);
        let mut inc = 0;
        if hi != u32::MAX {
            let mut v = c[i];
            if WM {
                wmask |= any_bit(hi & nonzero(&v)) << i;
            }
            // Without deep pixels no charge exceeds black.
            inc = if DEEP { !hi & cmp(&v, &k).0 } else { !hi & !eq_planes(&v, &k) };
            if inc != 0 {
                let last = inc & eq_planes(&v, &below);
                step_up(&mut v, inc);
                c[i] = v;
                arrived |= last;
                wmask |= any_bit(inc & !last) << i;
            }
        } else if WM {
            wmask |= any_bit(nonzero(&c[i])) << i;
        }
        if OUT {
            put::<REV>(out, i, !inc);
        }
    });
    (arrived, wmask)
}

/// What the white half of an undo step found ([`undo_white`]).
#[derive(Default, Clone, Copy)]
struct UndoWhite {
    /// Pixels whose codes change (gave their last boost back). With
    /// `undo`, also the pixels that gave a boost back.
    changed: u32,
    /// Pixels with boosts left to give back.
    undo: u32,
    /// Words with white pixels that move with normal drive.
    moving: u32,
}

/// White half of a 1-bit undo step, fused with the OLD plane: deep
/// white-target pixels give one boost back, and their OLD codes go to `out`.
/// Black-target pixels are left to [`undo_black`].
#[inline(never)]
#[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
fn undo_white<const REV: bool, const K: u8>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> UndoWhite {
    // The generic instance (a black rung no preset uses) runs from flash.
    if K == 0 {
        return undo_white_flash::<REV, K>(kmask, image, w0, c, out);
    }
    undo_white_body::<REV, K>(kmask, image, w0, c, out)
}

/// [`undo_white`] for the generic instance, kept out of IRAM.
#[inline(never)]
fn undo_white_flash<const REV: bool, const K: u8>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> UndoWhite {
    undo_white_body::<REV, K>(kmask, image, w0, c, out)
}

#[inline(always)]
fn undo_white_body<const REV: bool, const K: u8>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> UndoWhite {
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    let (k, kplus) = if K == 0 {
        let mut plus = *kmask;
        step(&mut plus, u32::MAX, 0);
        (*kmask, plus)
    } else {
        (planes_of(K), planes_of(K.wrapping_add(1)))
    };
    let mut acc = UndoWhite::default();
    unroll15!(i => {
        let (hi, _) = image.levels(w0 + i);
        let mut undo = 0;
        let mut v = c[i];
        // Only white targets with charge left have anything to do.
        let nz = if hi == 0 { 0 } else { hi & nonzero(&v) };
        if nz != 0 {
            undo = hi & cmp(&v, &k).1;
            // Still deep after the step (`undo` guards black = 31, where
            // black + 1 wraps to 0).
            let left = undo & cmp(&v, &kplus).1;
            if undo != 0 {
                step_down(&mut v, undo);
                c[i] = v;
            }
            acc.changed |= undo & !left;
            acc.undo |= left;
            // The other nonzero white pixels move with normal drive.
            acc.moving |= any_bit(nz & !left) << i;
        }
        put::<REV>(out, i, undo);
    });
    acc
}

/// White half of a 1-bit undo step for a pair without deep pixels: nothing
/// gives boosts back (OLD codes 0); returns the words whose nonzero white
/// pixels move with normal drive.
#[inline(never)]
#[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
fn white_moving(image: &impl Image, w0: usize, c: &[[u32; 5]; PAIR_WORDS], out: &mut [u32; PAIR_WORDS]) -> u32 {
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    out.fill(0);
    let mut moving = 0;
    for (i, v) in c.iter().enumerate() {
        let (hi, _) = image.levels(w0 + i);
        // Black targets only (common in an undo's white half): no loads.
        if hi != 0 {
            moving |= any_bit(hi & nonzero(v)) << i;
        }
    }
    moving
}

/// Black half of a 1-bit undo step (see [`undo_white`]): black-target
/// pixels below black get a pulse up (the undo waveform gives black one);
/// with `OUT`, their NEW codes go to `out`. Returns `(changed, deep,
/// moving)`: arrived pixels, deep black pixels, words still moving.
#[inline(never)]
#[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
fn undo_black<const REV: bool, const OUT: bool, const K: u8>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> (u32, u32, u32) {
    // The generic instance (a black rung no preset uses) runs from flash.
    if K == 0 {
        return undo_black_flash::<REV, OUT, K>(kmask, image, w0, c, out);
    }
    undo_black_body::<REV, OUT, K>(kmask, image, w0, c, out)
}

/// [`undo_black`] for the generic instance, kept out of IRAM.
#[inline(never)]
fn undo_black_flash<const REV: bool, const OUT: bool, const K: u8>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> (u32, u32, u32) {
    undo_black_body::<REV, OUT, K>(kmask, image, w0, c, out)
}

#[inline(always)]
fn undo_black_body<const REV: bool, const OUT: bool, const K: u8>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) -> (u32, u32, u32) {
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    let (k, kminus) =
        if K == 0 { (*kmask, planes_minus_one(kmask)) } else { (planes_of(K), planes_of(K.wrapping_sub(1))) };
    let (mut changed, mut deep, mut moving) = (0u32, 0u32, 0u32);
    unroll15!(i => {
        let (hi, _) = image.levels(w0 + i);
        let mut up = 0;
        if hi != u32::MAX {
            let mut v = c[i];
            let (below, above) = cmp(&v, &k);
            up = !hi & below;
            deep |= !hi & above;
            if up != 0 {
                let last = up & eq_planes(&v, &kminus);
                step_up(&mut v, up);
                c[i] = v;
                changed |= last;
                moving |= any_bit(up & !last) << i;
            }
        }
        if OUT {
            put::<REV>(out, i, !up);
        }
    });
    (changed, deep, moving)
}

/// OLD codes of a 1-bit row pair in an Undo refresh with deep pixels: the
/// deep pixels under a white target (they give a boost back).
#[inline(never)]
#[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
fn undo_old<const K: u8, const REV: bool>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &[[u32; 5]; PAIR_WORDS],
    out: &mut [u32; PAIR_WORDS],
) {
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    let k = if K == 0 { *kmask } else { planes_of(K) };
    unroll15!(i => {
        let (hi, _) = image.levels(w0 + i);
        put::<REV>(out, i, hi & cmp(&c[i], &k).1);
    });
}

/// Pair state gathered while stepping its words ([`special_word`]).
#[derive(Default)]
struct Acc {
    changed: u32,
    undo_any: u32,
    deep_any: u32,
    moving: u32,
    undid: u32,
}

/// Step word `i` of a 1-bit pair under mode `M` (boost, undo of a pair with
/// or without deep pixels) and gather its state after the step into `acc`.
/// Returns the pixels pulsed toward black (NEW code 0).
#[inline(always)]
fn special_word<const M: u8>(k: &Planes, hi: u32, slot: &mut [u32; 5], acc: &mut Acc, i: usize) -> u32 {
    let mut v = *slot;
    let black = match M {
        MODE_BOOST => {
            let (below, _) = cmp(&v, &k.kmask);
            let (under, _) = cmp(&v, &k.klimit);
            let inc = !hi & !below & under;
            if inc == 0 {
                return 0;
            }
            // Codes change where a pixel reaches the limit.
            acc.changed |= inc & eq_planes(&v, &k.lminus);
            step_up(&mut v, inc);
            inc
        }
        MODE_UNDO_DEEP if hi == u32::MAX => {
            // All 32 pixels target white: deep ones give a boost back,
            // nothing else is pulsed. Pixels that reach black continue
            // with normal drive, as do nonzero pixels that were not deep.
            let (_, above) = cmp(&v, &k.kmask);
            let nz = nonzero(&v);
            let last = above & eq_planes(&v, &k.kplus);
            step_down(&mut v, above);
            acc.changed |= last;
            acc.undid |= above;
            acc.undo_any |= above & !last;
            acc.deep_any |= above & !last;
            acc.moving |= any_bit((nz & !above) | last) << i;
            0
        }
        MODE_UNDO_DEEP if hi == 0 => {
            // All 32 pixels target black: those below black get a pulse
            // (the undo LUT gives black one); deep ones hold.
            let (below, above) = cmp(&v, &k.kmask);
            let last = below & eq_planes(&v, &k.kminus);
            step_up(&mut v, below);
            acc.changed |= last;
            acc.deep_any |= above;
            acc.moving |= any_bit(below & !last) << i;
            below
        }
        MODE_UNDO_DEEP => {
            let (below, above) = cmp(&v, &k.kmask);
            let nz = nonzero(&v);
            let up = !hi & below;
            let undo = hi & above;
            if up | undo == 0 {
                // Nothing to step: deep black stays, the rest is settled
                // or moves with normal drive.
                acc.deep_any |= above;
                acc.moving |= any_bit(hi & nz & !above) << i;
                return 0;
            }
            step_full(&mut v, up, undo);
            let (below2, above2) = cmp(&v, &k.kmask);
            let up2 = !hi & below2;
            let undo2 = hi & above2;
            acc.changed |= (up ^ up2) | (undo ^ undo2);
            acc.undid |= undo;
            acc.undo_any |= undo2;
            acc.deep_any |= above2;
            acc.moving |= any_bit(up2 | (hi & nz & !above2)) << i;
            up
        }
        _ => {
            // MODE_UNDO_FLAT: black pulses only.
            let up = !hi & !eq_planes(&v, &k.kmask);
            let up2 = up & !eq_planes(&v, &k.kminus);
            let nz = nonzero(&v);
            step_full(&mut v, up, 0);
            acc.changed |= up ^ up2;
            acc.moving |= any_bit(up2 | (hi & nz)) << i;
            up
        }
    };
    *slot = v;
    black
}

/// Whether any pixel of a 1-bit row pair without deep pixels is off its
/// target (charge not at black under a black target, or nonzero under a
/// white one).
#[inline(always)]
fn flat_moving<const K: u8>(kmask: &[u32; 5], image: &impl Image, w0: usize, c: &[[u32; 5]; PAIR_WORDS]) -> bool {
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    let k = if K == 0 { *kmask } else { planes_of(K) };
    // Stops at the first moving word: usually the first one.
    c.iter().enumerate().any(|(i, v)| {
        let (hi, _) = image.levels(w0 + i);
        (!hi & !eq_planes(v, &k)) | (hi & nonzero(v)) != 0
    })
}

/// Whether the row pair at word `w0` has settled black pixels that the
/// next boost may deepen: black target, charge from black `K` up to below
/// the boost limit `L` (0, 0: `kmask`, `klimit`).
#[inline(never)]
#[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
fn boost_scan<const GRAY: bool, const K: u8, const L: u8>(
    kmask: &[u32; 5],
    klimit: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &[[u32; 5]; PAIR_WORDS],
) -> bool {
    if K == 0 {
        return boost_scan_flash::<GRAY>(kmask, klimit, image, w0, c);
    }
    boost_scan_body::<GRAY, K, L>(kmask, klimit, image, w0, c)
}

/// [`boost_scan`] for the generic instance, kept out of IRAM.
#[inline(never)]
fn boost_scan_flash<const GRAY: bool>(
    kmask: &[u32; 5],
    klimit: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &[[u32; 5]; PAIR_WORDS],
) -> bool {
    boost_scan_body::<GRAY, 0, 0>(kmask, klimit, image, w0, c)
}

#[inline(always)]
fn boost_scan_body<const GRAY: bool, const K: u8, const L: u8>(
    kmask: &[u32; 5],
    klimit: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &[[u32; 5]; PAIR_WORDS],
) -> bool {
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    let (k, l) = if K == 0 { (*kmask, *klimit) } else { (planes_of(K), planes_of(L)) };
    if GRAY {
        return c.iter().enumerate().any(|(i, v)| {
            let (hi, lo) = image.levels(w0 + i);
            let black = black_target::<true>(hi, lo);
            black != 0 && black & !cmp(v, &k).0 & cmp(v, &l).0 != 0
        });
    }
    unroll15!(i => {
        let hi = image.levels(w0 + i).0;
        if !hi & !cmp(&c[i], &k).0 & cmp(&c[i], &l).0 != 0 {
            return true;
        }
    });
    false
}

/// `(touched, undo)` of a 1-bit row pair that may hold deep pixels:
/// whether any pixel is off its target (below black under a black target,
/// nonzero under a white one) and whether any must give boosts back (deep
/// under a white target). Stops at the first word that needs an undo.
#[inline(always)]
fn deep_touched<const K: u8>(
    kmask: &[u32; 5],
    image: &impl Image,
    w0: usize,
    c: &[[u32; 5]; PAIR_WORDS],
) -> (bool, bool) {
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    let k = if K == 0 { *kmask } else { planes_of(K) };
    let (mut i, mut touched) = (0, false);
    while i < PAIR_WORDS && !touched {
        let (hi, _) = image.levels(w0 + i);
        let v = &c[i];
        i += 1;
        if hi == 0 {
            // Black targets only: none gives boosts back.
            touched = cmp(v, &k).0 != 0;
            continue;
        }
        let nz = nonzero(v);
        if hi == u32::MAX && nz == 0 {
            continue;
        }
        let (below, above) = cmp(v, &k);
        if hi & above != 0 {
            return (true, true);
        }
        touched = (!hi & below) | (hi & nz) != 0;
    }
    if !touched {
        return (false, false);
    }
    // Touched: only the undo question is left, for the words not scanned
    // yet; black-target words cannot need one.
    while i < PAIR_WORDS {
        let (hi, _) = image.levels(w0 + i);
        if hi != 0 && hi & cmp(&c[i], &k).1 != 0 {
            return (true, true);
        }
        i += 1;
    }
    (true, false)
}

/// Store code word `i` of a row pair into `out`. With `REV` the pair's two
/// rows are swapped on the way, as [`swap_rows`] does: the pair's 60 bytes
/// rotate by 30 bytes, so the low half of word `i` becomes the high half of
/// word `(i + 7) % 15` and its high half the low half of word
/// `(i + 8) % 15`. Meant for unrolled loops, where `i` is a constant.
#[inline(always)]
fn put<const REV: bool>(out: &mut [u32; PAIR_WORDS], i: usize, v: u32) {
    if !REV {
        out[i] = v.to_le();
        return;
    }
    let lo = 2 * ((i + 7) % PAIR_WORDS) + 1;
    let hi = 2 * ((i + 8) % PAIR_WORDS);
    let h = out.as_mut_ptr().cast::<u16>();
    // SAFETY: `out` spans 30 u16 halves and is u32 aligned; `lo` and `hi`
    // are below 30 (twice an index modulo 15, plus at most 1).
    unsafe {
        h.add(lo).write((v as u16).to_le());
        h.add(hi).write(((v >> 16) as u16).to_le());
    }
}

/// One normal-drive step of a row pair without deep pixels: returns the
/// pixels that arrived and the words still moving (bit `i` = word `i`).
/// With `NEW`, also writes the pair's R13h codes (taken before the step)
/// into `new`, so that encoding and accounting share one pass. Gray images
/// step only the `words` still moving (bit `i` = word `i`; the others are
/// settled); 1-bit images step every word.
#[inline(never)]
#[cfg_attr(feature = "iram", unsafe(link_section = ".rwtext"))]
fn step_flat<const GRAY: bool, const NEW: bool, const REV: bool, const K: u8, const DEEP: bool>(
    kmask: &[u32; 5],
    rungs: &[u32; 20],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    new: &mut [u32; PAIR_WORDS],
    words: u32,
) -> (u32, u32) {
    // The generic 1-bit instance (a black rung no preset uses) runs from
    // flash: IRAM holds only the instances that are used every frame.
    if !GRAY && K == 0 {
        return step_flat_flash::<GRAY, NEW, REV, K, DEEP>(kmask, rungs, image, w0, c, new, words);
    }
    step_flat_body::<GRAY, NEW, REV, K, DEEP>(kmask, rungs, image, w0, c, new, words)
}

/// [`step_flat`] for the generic 1-bit instance, kept out of IRAM.
#[inline(never)]
fn step_flat_flash<const GRAY: bool, const NEW: bool, const REV: bool, const K: u8, const DEEP: bool>(
    kmask: &[u32; 5],
    rungs: &[u32; 20],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    new: &mut [u32; PAIR_WORDS],
    words: u32,
) -> (u32, u32) {
    step_flat_body::<GRAY, NEW, REV, K, DEEP>(kmask, rungs, image, w0, c, new, words)
}

#[inline(always)]
fn step_flat_body<const GRAY: bool, const NEW: bool, const REV: bool, const K: u8, const DEEP: bool>(
    kmask: &[u32; 5],
    rungs: &[u32; 20],
    image: &impl Image,
    w0: usize,
    c: &mut [[u32; 5]; PAIR_WORDS],
    new: &mut [u32; PAIR_WORDS],
    words: u32,
) -> (u32, u32) {
    // One bounds check for the pair instead of one per word.
    assert!(w0 + PAIR_WORDS <= crate::frame::WORDS);
    let (mut arrived, mut wmask) = (0u32, 0u32);
    if GRAY {
        let below = planes_minus_one(kmask);
        for (i, slot) in c.iter_mut().enumerate() {
            if words >> i & 1 == 0 {
                // Settled word: nothing steps, NEW codes hold.
                if NEW {
                    put::<REV>(new, i, u32::MAX);
                }
                continue;
            }
            step_word::<true, NEW, REV, DEEP>(
                kmask,
                &below,
                rungs,
                image.levels(w0 + i),
                slot,
                new,
                i,
                &mut arrived,
                &mut wmask,
            );
        }
    } else {
        let (kmask, below) =
            if K == 0 { (*kmask, planes_minus_one(kmask)) } else { (planes_of(K), planes_of(K.wrapping_sub(1))) };
        let kmask = &kmask;
        unroll15!(i => {
            step_word::<false, NEW, REV, DEEP>(kmask, &below, rungs, image.levels(w0 + i), &mut c[i], new, i, &mut arrived, &mut wmask);
        });
    }
    (arrived, wmask)
}

/// One word of [`step_flat`]. `below` is the charge one below black. Gray
/// words with only black and white pixels take the 1-bit step.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn step_word<const GRAY: bool, const NEW: bool, const REV: bool, const DEEP: bool>(
    kmask: &[u32; 5],
    below: &[u32; 5],
    rungs: &[u32; 20],
    (hi, lo): (u32, u32),
    slot: &mut [u32; 5],
    new: &mut [u32; PAIR_WORDS],
    i: usize,
    arrived: &mut u32,
    wmask: &mut u32,
) {
    if GRAY && hi == lo {
        // Only black and white pixels: the 1-bit step (black is never
        // tilted, white is rung 0).
        return step_word::<false, NEW, REV, DEEP>(kmask, below, rungs, (hi, hi), slot, new, i, arrived, wmask);
    }
    if !GRAY && !DEEP && hi == u32::MAX {
        // All 32 pixels target white: step down whatever is nonzero.
        if NEW {
            put::<REV>(new, i, u32::MAX);
        }
        let upper = slot[1] | slot[2] | slot[3] | slot[4];
        let dec = upper | slot[0];
        if dec == 0 {
            return;
        }
        let moving = if dec & !slot[0] == 0 {
            // Every stepped pixel is odd: no borrow past bit 0.
            slot[0] ^= dec;
            upper | slot[0]
        } else {
            let mut v = *slot;
            step_down(&mut v, dec);
            *slot = v;
            nonzero(&v)
        };
        *arrived |= dec & !moving;
        *wmask |= any_bit(moving) << i;
        return;
    }
    if !GRAY && !DEEP && hi == 0 {
        // All 32 pixels target black: step up whatever is below it; those
        // one below black arrive.
        let mut v = *slot;
        let at = eq_planes(&v, kmask);
        if NEW {
            put::<REV>(new, i, at);
        }
        if at == u32::MAX {
            return;
        }
        let inc = !at;
        let last = eq_planes(&v, below);
        step_up(&mut v, inc);
        *slot = v;
        *arrived |= last;
        *wmask |= any_bit(inc & !last) << i;
        return;
    }
    let mut v = *slot;
    if !GRAY {
        // Mixed word: pixels one step from their target arrive (one below
        // black, or at charge 1 with a white target).
        let at = eq_planes(&v, kmask);
        let nz = nonzero(&v);
        // With deep pixels: those hold (an Undo gives their boosts back).
        let deep = if DEEP { cmp(&v, kmask).1 } else { 0 };
        let inc = !hi & !at & !deep;
        let dec = hi & nz & !deep;
        if NEW {
            put::<REV>(new, i, !inc);
        }
        if DEEP && inc | dec == 0 {
            // Settled or deep: nothing moves.
            return;
        }
        let last = (inc & eq_planes(&v, below)) | (dec & !(v[1] | v[2] | v[3] | v[4]));
        step_full(&mut v, inc, dec);
        *slot = v;
        *arrived |= last;
        *wmask |= any_bit((inc | dec) & !last) << i;
        return;
    }
    // Gray: one target per word (as in `dir_flat` / `dir_deep`). Pixels
    // not stepped are at their target (or deep, holding); a stepped pixel
    // keeps moving unless it reached its target.
    let t = target_with(rungs, hi, lo);
    let (lt, gt) = cmp(&v, &t);
    let (inc, dec) = if DEEP { (lt, gt & !cmp(&v, kmask).1) } else { (lt, gt) };
    if NEW {
        put::<REV>(new, i, !inc);
    }
    let both = inc | dec;
    if both == 0 {
        return;
    }
    step(&mut v, inc, dec);
    *slot = v;
    let at = both & eq_planes(&v, &t);
    *arrived |= at;
    *wmask |= any_bit(both & !at) << i;
}

/// [`step`] without the early exit (straight-line code).
#[inline(always)]
fn step_full(c: &mut [u32; 5], inc: u32, dec: u32) {
    let (mut carry, mut borrow) = (inc, dec);
    for cj in c.iter_mut() {
        let ncarry = *cj & carry;
        let nborrow = !*cj & borrow;
        *cj ^= carry | borrow;
        carry = ncarry;
        borrow = nborrow;
    }
}

/// 1 if `x` is nonzero, else 0, without a branch.
#[inline(always)]
fn any_bit(x: u32) -> u32 {
    (x | x.wrapping_neg()) >> 31
}

/// Write the encoded pair `src` into `dst` with its two rows swapped: a
/// rotation of its 60 bytes by 30, i.e. by 7.5 words. Output word `i` takes
/// the high half of input word `i + 7` and the low half of word `i + 8`
/// (indices modulo 15).
#[inline(always)]
fn swap_rows(src: &[u32; PAIR_WORDS], dst: &mut [u32; PAIR_WORDS]) {
    let t = src.map(u32::from_le);
    let rot = |a: u32, b: u32| ((a >> 16) | (b << 16)).to_le();
    for i in 0..7 {
        dst[i] = rot(t[i + 7], t[i + 8]);
    }
    dst[7] = rot(t[14], t[0]);
    for i in 8..PAIR_WORDS {
        dst[i] = rot(t[i - 8], t[i - 7]);
    }
}

/// The bytes of encoded words, in controller order (for the SPI transfer).
pub fn words_as_bytes(words: &[u32]) -> &[u8] {
    // SAFETY: u8 has no alignment requirement and every bit pattern is
    // valid; the length covers exactly the same memory.
    unsafe { core::slice::from_raw_parts(words.as_ptr().cast::<u8>(), words.len() * 4) }
}

/// Byte columns (bit = column 0..29) covered by each word of a row pair.
const WORD_COLS: [u32; PAIR_WORDS] = {
    let mut t = [0u32; PAIR_WORDS];
    let mut px = 0;
    while px < 2 * crate::frame::WIDTH {
        t[px / 32] |= 1 << (px % crate::frame::WIDTH / 8);
        px += 8;
    }
    t
};

/// Every word of a row pair (bit i = word i).
const ALL_WORDS: u16 = (1 << PAIR_WORDS) - 1;

/// [`WORD_COLS`] unions for every subset of five consecutive words: entry
/// `j][m]` covers the words `5j + b` for the bits `b` set in `m`.
const WORD_COLS5: [[u32; 32]; 3] = {
    let mut t = [[0u32; 32]; 3];
    let mut j = 0;
    while j < 3 {
        let mut m = 0;
        while m < 32 {
            let mut b = 0;
            while b < 5 {
                if m >> b & 1 != 0 {
                    t[j][m] |= WORD_COLS[5 * j + b];
                }
                b += 1;
            }
            m += 1;
        }
        j += 1;
    }
    t
};

/// Byte columns covered by the words set in `wmask` (bit i = word i of a
/// row pair). Column resolution is one word (32 pixels).
#[inline(always)]
fn words_to_cols(wmask: u32) -> u32 {
    let m = wmask as usize;
    WORD_COLS5[0][m & 31] | WORD_COLS5[1][m >> 5 & 31] | WORD_COLS5[2][m >> 10 & 31]
}

/// Encode a column mask as `first | last << 8` (empty: first > last).
#[inline]
fn cols_range(m: u32) -> u16 {
    if m == 0 {
        return 0x00ff;
    }
    let first = m.trailing_zeros() as u16;
    let last = 31 - m.leading_zeros() as u16;
    first | last << 8
}

#[cfg(test)]
mod tests;
