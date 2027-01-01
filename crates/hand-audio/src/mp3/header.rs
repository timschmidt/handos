//! MPEG audio frame header parsing.
//!
//! changed: frame sync and frame lengths are the stream layer's; mbop3's
//! functions for them are left out, and Layer I's (refused).

pub(in crate::mp3) const HDR_SIZE: usize = 4;

/// A 4 byte frame header.
#[derive(Clone, Copy, Default)]
pub(in crate::mp3) struct Header(pub [u8; 4]);

impl Header {
    /// The header at the start of `h`, which must be at least 4 bytes.
    #[inline]
    pub fn at(h: &[u8]) -> Header {
        Header([h[0], h[1], h[2], h[3]])
    }

    pub fn is_mono(self) -> bool {
        self.0[3] & 0xC0 == 0xC0
    }
    pub fn is_ms_stereo(self) -> bool {
        self.0[3] & 0xE0 == 0x60
    }
    pub fn is_crc(self) -> bool {
        self.0[1] & 1 == 0
    }
    pub fn test_mpeg1(self) -> bool {
        self.0[1] & 0x8 != 0
    }
    /// Intensity stereo: the mode extension speaks only in joint stereo
    /// (ISO 11172-3 §2.4.2.3).
    pub fn is_i_stereo(self) -> bool {
        self.0[3] & 0xD0 == 0x50
    }
    pub fn test_ms_stereo(self) -> bool {
        self.0[3] & 0x20 != 0
    }
    pub fn sample_rate(self) -> u8 {
        (self.0[2] >> 2) & 3
    }
    /// Sample rate index across MPEG versions: 0-2 MPEG-2.5, 3-5 MPEG-2, 6-8 MPEG-1.
    pub fn my_sample_rate(self) -> u8 {
        self.sample_rate() + (((self.0[1] >> 3) & 1) + ((self.0[1] >> 4) & 1)) * 3
    }
    pub fn is_frame_576(self) -> bool {
        self.0[1] & 14 == 2
    }

    /// Samples per channel in a frame.
    pub fn frame_samples(self) -> u32 {
        1152 >> (self.is_frame_576() as u32)
    }
}
