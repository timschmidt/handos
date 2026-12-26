//! Register LUTs for the fast-update mode (UC8253c manual pp. 22–26).
//!
//! The fast mode uses the KW pixel mode with both RAM planes and a
//! *symmetric* LUT assignment, so the result does not depend on which RAM
//! plane the controller treats as OLD or NEW after a refresh:
//!
//! | {NEW, OLD} | LUT (CDI DDX=01) | Use                |
//! |------------|------------------|--------------------|
//! | 1, 1       | LUTWW (R21h)     | drive toward white |
//! | 0, 0       | LUTKK (R24h)     | drive toward black |
//! | 1, 0       | LUTKW (R22h)     | hold               |
//! | 0, 1       | LUTWK (R23h)     | hold               |
//!
//! A waveform is up to four phases executed once per refresh. In each phase
//! the VCOM level and the source level of the three pixel classes are chosen
//! independently; the controller appends two ground frames at the end.

/// Source level: ground.
pub const SRC_GND: u8 = 0b00;
/// Source level: VSH (positive; darkens on this panel).
pub const SRC_VSH: u8 = 0b01;
/// Source level: VSL (negative; lightens on this panel).
pub const SRC_VSL: u8 = 0b10;
/// VCOM level: VCOM_DC.
pub const VCOM_DC: u8 = 0b00;
/// VCOM level: VSH + VCOM_DC.
pub const VCOM_HIGH: u8 = 0b01;
/// VCOM level: VSL + VCOM_DC.
pub const VCOM_LOW: u8 = 0b10;

/// PLL code of every fast waveform: 160 Hz. Each gate line then stays open
/// 30 % longer than at 200 Hz (the non-overlap times are fixed), so pixels
/// settle, and a drive refresh of 2 + 2 frames still takes 25 ms.
pub const PLL: u8 = 27;

/// Source rail code of every fast waveform: ±10 V.
///
/// At the controller's default ±15 V the gate supply (±20 V) collapses while
/// a page changes. Gates then neither open nor close fully: black pixels
/// that only hold leak toward the white level of their column and fade, and
/// black drive gets weaker. ±10 V keeps the supply up, blackens as fast and
/// leaves held pixels alone.
pub const RAIL: u8 = 0x26;

/// Source discharge time of every fast waveform: 4 × 650 ns (RE3h).
///
/// Between two gate lines each source line is first shorted to ground.
/// Without it a held pixel keeps part of the level of the row scanned next
/// to it, so black beside whitening rows fades.
pub const DISCHARGE: u8 = 0x04;

/// Error building a waveform.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LutError {
    /// Each phase may have at most 63 frames and the total must be nonzero.
    Frames,
    /// PLL code must be 0..=31.
    Pll,
    /// VCOM_DC code out of range (0..=0x64, −0.1 V..−10.1 V).
    Vcom,
    /// Source rail code out of range (0..=0x3f, ±2.4 V..±15 V).
    Rail,
}

/// One LUT phase.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Phase {
    /// Frames in this phase (0 = unused).
    pub frames: u8,
    /// VCOM level code.
    pub vcom: u8,
    /// Source level for pixels driven toward black.
    pub black: u8,
    /// Source level for pixels driven toward white.
    pub white: u8,
    /// Source level for held pixels.
    pub hold: u8,
}

impl Phase {
    const NONE: Phase = Phase { frames: 0, vcom: 0, black: 0, white: 0, hold: 0 };

    /// VCOM at DC; black/white driven to the rails; held pixels grounded.
    pub const fn dc(frames: u8) -> Self {
        Phase { frames, vcom: VCOM_DC, black: SRC_VSH, white: SRC_VSL, hold: SRC_GND }
    }

    /// VCOM at VSL: black-driven pixels see twice VSH, everything else ~0 V.
    pub const fn boost_black(frames: u8) -> Self {
        Phase { frames, vcom: VCOM_LOW, black: SRC_VSH, white: SRC_VSL, hold: SRC_VSL }
    }

    /// VCOM at VSH: white-driven pixels see twice VSL, everything else ~0 V.
    pub const fn boost_white(frames: u8) -> Self {
        Phase { frames, vcom: VCOM_HIGH, black: SRC_VSH, white: SRC_VSL, hold: SRC_VSH }
    }
}

/// Fast-mode waveform parameters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FastWaveform {
    /// PLL frame-rate code (R30h), see [`pll_hz`] and [`PLL`].
    pub pll: u8,
    /// TCON (R60h) gate/source non-overlap. 0x00 is the shortest (2.6 µs
    /// each), which leaves the longest gate-on time per line; the default
    /// 0x22 leaves almost none above 150 Hz.
    pub tcon: u8,
    /// Phases in execution order.
    pub phases: [Phase; 4],
    /// VCOM_DC register (R82h) code: −0.1 V − 0.1 V × code. `None` leaves
    /// the register untouched. Note that after reset the register does *not*
    /// hold its documented 0 on this panel: held pixels then darken on every
    /// scan. Code 0 (−0.1 V) is the measured hold-neutral setting.
    pub vdcs: Option<u8>,
    /// Source rails: VSH and VSL codes of R01h, ±(2.4 + 0.2 × code) V. Both
    /// are the same, or equal pulses would not balance. See [`RAIL`].
    pub rail: u8,
    /// RE3h: source (low four bits) and VCOM (high) discharge width at a
    /// level change. See [`DISCHARGE`].
    pub discharge: u8,
}

impl Default for FastWaveform {
    fn default() -> Self {
        Self::dc(PLL, 2)
    }
}

/// Nominal frame frequency of a PLL code, in Hz.
pub const fn pll_hz(code: u8) -> u32 {
    if code < 24 { (code as u32 + 1) * 5 } else { (code as u32 - 24) * 10 + 130 }
}

/// All five tables, ready for R20h..R24h.
pub struct LutSet {
    /// R20h, 56 bytes.
    pub vcom: [u8; 56],
    /// R21h, 42 bytes.
    pub ww: [u8; 42],
    /// R22h, 56 bytes.
    pub kw: [u8; 56],
    /// R23h, 56 bytes.
    pub wk: [u8; 56],
    /// R24h, 56 bytes.
    pub kk: [u8; 56],
}

impl FastWaveform {
    /// Single DC phase of `frames` frames.
    pub const fn dc(pll: u8, frames: u8) -> Self {
        Self {
            pll,
            tcon: 0x00,
            phases: [Phase::dc(frames), Phase::NONE, Phase::NONE, Phase::NONE],
            vdcs: Some(0),
            rail: RAIL,
            discharge: DISCHARGE,
        }
    }

    /// Deepening waveform: `boost` frames with VCOM at the low rail (black
    /// pixels see twice VSH, all others 0 V), then `close` frames with VCOM back
    /// at VCOM_DC where black pixels get a normal VSH pulse and all others
    /// 0 V. The closing frames also bring VCOM back while the gates still
    /// scan, which keeps white undisturbed. Black receives `2 * boost +
    /// close` frames of normal drive. Use only with a full-panel
    /// scan window.
    pub const fn deepen(pll: u8, boost: u8, close: u8) -> Self {
        Self {
            pll,
            tcon: 0x00,
            phases: [
                Phase::boost_black(boost),
                Phase { frames: close, vcom: VCOM_DC, black: SRC_VSH, white: SRC_GND, hold: SRC_GND },
                Phase::NONE,
                Phase::NONE,
            ],
            vdcs: Some(0),
            rail: RAIL,
            discharge: DISCHARGE,
        }
    }

    /// Clean ("shake") waveform at VCOM_DC: white-driven pixels get
    /// `frames / 2` frames of VSH, then twice as many of VSL, then
    /// `frames / 2` of VSH again; black-driven pixels the mirror image;
    /// held pixels nothing. Exactly DC balanced. Repeated, it erases the
    /// ghosts that sustained partial motion leaves on white (see
    /// [`FastDisplay::fast_clean`](crate::FastDisplay::fast_clean)).
    /// Whitening acts about three times faster than darkening, so a shake
    /// that ends on its whitening half leaves white clearly whiter than a
    /// factory refresh; the closing darkening quarter reduces that.
    pub const fn shake(pll: u8, frames: u8) -> Self {
        let a = if frames < 2 { 1 } else { frames / 2 };
        let darken = Phase { frames: a, vcom: VCOM_DC, black: SRC_VSL, white: SRC_VSH, hold: SRC_GND };
        Self {
            pll,
            tcon: 0x00,
            phases: [
                darken,
                Phase { frames: 2 * a, vcom: VCOM_DC, black: SRC_VSH, white: SRC_VSL, hold: SRC_GND },
                darken,
                Phase::NONE,
            ],
            vdcs: Some(0),
            rail: RAIL,
            discharge: DISCHARGE,
        }
    }

    /// Undo waveform at VCOM_DC: a normal pulse of `pulse` frames (black
    /// VSH, white VSL), then `extra` more frames of VSL for white only.
    /// With `pulse + extra` equal to a boost's drive in frames, white-driven
    /// pixels give exactly one boost back while black-driven pixels take one
    /// normal step.
    pub const fn undo(pll: u8, pulse: u8, extra: u8) -> Self {
        Self {
            pll,
            tcon: 0x00,
            phases: [
                Phase::dc(pulse),
                Phase { frames: extra, vcom: VCOM_DC, black: SRC_GND, white: SRC_VSL, hold: SRC_GND },
                Phase::NONE,
                Phase::NONE,
            ],
            vdcs: Some(0),
            rail: RAIL,
            discharge: DISCHARGE,
        }
    }

    /// Stride waveform, for a picture that will soon be replaced: `extra`
    /// frames of normal drive for black only, given at twice the voltage in
    /// half the time (VCOM at the low rail, everything else sees 0 V), then
    /// `both` frames at VCOM_DC that drive black and white pixels. Black
    /// receives `extra + both` frames of normal drive and white `both`. The
    /// old picture is erased last, so there is always one to see. Use only
    /// with a full-panel scan window.
    pub const fn stride(pll: u8, extra: u8, both: u8) -> Self {
        let odd = Phase { frames: extra % 2, vcom: VCOM_DC, black: SRC_VSH, white: SRC_GND, hold: SRC_GND };
        let phases = if extra == 0 {
            [Phase::dc(both), Phase::NONE, Phase::NONE, Phase::NONE]
        } else {
            [Phase::boost_black(extra / 2), Phase::dc(both), odd, Phase::NONE]
        };
        Self { pll, tcon: 0x00, phases, vdcs: Some(0), rail: RAIL, discharge: DISCHARGE }
    }

    /// Boosted (VCOM swing) waveform: `black` frames of 2 × VSH black drive,
    /// then `white` frames of 2 × VSL white drive.
    pub const fn boost(pll: u8, black: u8, white: u8) -> Self {
        Self {
            pll,
            tcon: 0x00,
            phases: [Phase::boost_black(black), Phase::boost_white(white), Phase::NONE, Phase::NONE],
            vdcs: Some(0),
            rail: RAIL,
            discharge: DISCHARGE,
        }
    }

    /// Active frames per refresh.
    pub fn frames(&self) -> u32 {
        self.phases.iter().map(|p| u32::from(p.frames)).sum()
    }

    /// Validate parameters.
    pub fn check(&self) -> Result<(), LutError> {
        if self.frames() == 0 || self.phases.iter().any(|p| p.frames > 63) {
            return Err(LutError::Frames);
        }
        if self.pll > 31 {
            return Err(LutError::Pll);
        }
        if self.vdcs.is_some_and(|v| v > 0x64) {
            return Err(LutError::Vcom);
        }
        if self.rail > 0x3f {
            return Err(LutError::Rail);
        }
        Ok(())
    }

    /// Nominal refresh time including the two automatic ground frames, in µs.
    pub fn nominal_refresh_us(&self) -> u32 {
        (self.frames() + 2) * 1_000_000 / pll_hz(self.pll)
    }

    /// Swap the black and white source levels in every phase.
    pub fn inverted(mut self) -> Self {
        for p in self.phases.iter_mut() {
            core::mem::swap(&mut p.black, &mut p.white);
        }
        self
    }

    fn table<const N: usize>(&self, level: impl Fn(&Phase) -> u8) -> [u8; N] {
        let mut out = [0u8; N];
        let enc = |p: &Phase| (level(p) << 6) | p.frames;
        let used = self.phases.iter().rposition(|p| p.frames != 0).unwrap_or(0);
        // One group: state 1 = phases 1,2; state 2 = phases 3,4.
        out[0] = 1;
        out[1] = enc(&self.phases[0]);
        out[2] = enc(&self.phases[1]);
        out[5] = 1;
        if used >= 2 {
            out[3] = enc(&self.phases[2]);
            out[4] = enc(&self.phases[3]);
            out[6] = 1;
        }
        out
    }

    /// Encode the five tables.
    pub fn luts(&self) -> Result<LutSet, LutError> {
        self.check()?;
        Ok(LutSet {
            vcom: self.table(|p| p.vcom),
            ww: self.table(|p| p.white),
            kw: self.table(|p| p.hold),
            wk: self.table(|p| p.hold),
            kk: self.table(|p| p.black),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_single_phase_tables() {
        let w = FastWaveform::default();
        let l = w.luts().unwrap();
        assert_eq!(&l.ww[..7], &[1, 0x82, 0, 0, 0, 1, 0]);
        assert_eq!(&l.kk[..7], &[1, 0x42, 0, 0, 0, 1, 0]);
        assert_eq!(&l.kw[..7], &[1, 0x02, 0, 0, 0, 1, 0]);
        assert_eq!(&l.vcom[..7], &[1, 0x02, 0, 0, 0, 1, 0]);
        assert!(l.ww[7..].iter().all(|&b| b == 0));
        assert_eq!(pll_hz(31), 200);
        assert_eq!(pll_hz(19), 100);
        assert_eq!(w.nominal_refresh_us(), 25_000);
    }

    #[test]
    fn encodes_boost_tables() {
        let l = FastWaveform::boost(31, 2, 2).luts().unwrap();
        assert_eq!(&l.vcom[..7], &[1, 0x82, 0x42, 0, 0, 1, 0]);
        assert_eq!(&l.kk[..7], &[1, 0x42, 0x42, 0, 0, 1, 0]);
        assert_eq!(&l.ww[..7], &[1, 0x82, 0x82, 0, 0, 1, 0]);
        assert_eq!(&l.kw[..7], &[1, 0x82, 0x42, 0, 0, 1, 0]);
    }

    #[test]
    fn four_phases_use_second_state() {
        let mut w = FastWaveform::boost(31, 1, 1);
        w.phases[2] = Phase::boost_black(1);
        w.phases[3] = Phase::boost_white(1);
        let l = w.luts().unwrap();
        assert_eq!(&l.vcom[..7], &[1, 0x81, 0x41, 0x81, 0x41, 1, 1]);
        assert_eq!(w.nominal_refresh_us(), 30_000);
    }

    /// The engine accounts a stride by these doses, so they must be exact.
    #[test]
    fn stride_gives_the_drive_that_it_is_asked_for() {
        let volts = |src: u8, vcom: u8| [0i32, 1, -1][usize::from(src)] - [0, 1, -1][usize::from(vcom)];
        for extra in 0..=32u8 {
            let w = FastWaveform::stride(PLL, extra, 8);
            let dose = |src: fn(&Phase) -> u8| -> i32 {
                w.phases.iter().map(|p| i32::from(p.frames) * volts(src(p), p.vcom)).sum()
            };
            assert_eq!((dose(|p| p.black), dose(|p| p.white)), (i32::from(extra) + 8, -8), "{extra}");
            // Held pixels see nothing at any time, not only in the sum.
            assert!(w.phases.iter().all(|p| p.frames == 0 || volts(p.hold, p.vcom) == 0));
            assert!(w.luts().is_ok());
        }
    }

    #[test]
    fn shake_is_dc_balanced_and_ends_darkening() {
        let volts = |src: u8| match src {
            SRC_VSH => 1i32,
            SRC_VSL => -1,
            _ => 0,
        };
        for frames in 0..=40u8 {
            let w = FastWaveform::shake(31, frames);
            let (mut white, mut black) = (0, 0);
            for p in &w.phases {
                assert_eq!(p.vcom, VCOM_DC);
                assert_eq!(p.hold, SRC_GND);
                white += i32::from(p.frames) * volts(p.white);
                black += i32::from(p.frames) * volts(p.black);
            }
            assert_eq!((white, black), (0, 0), "frames {frames}");
            // White-driven pixels close on a darkening (VSH) quarter.
            assert_eq!(w.phases[2].white, SRC_VSH);
            assert!(w.luts().is_ok());
        }
    }
}
