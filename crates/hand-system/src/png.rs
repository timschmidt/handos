//! A picture in black and white as a PNG, without compression: what was made with dots for greys would hardly get
//! smaller, and this needs no memory.

use hand_image::thumb::crc32;

/// Writes the chunks of one file.
struct Out<'a>(&'a mut [u8], usize);

impl Out<'_> {
    fn put(&mut self, b: &[u8]) -> Option<()> {
        self.0.get_mut(self.1..self.1 + b.len())?.copy_from_slice(b);
        self.1 += b.len();
        Some(())
    }

    /// The sum of everything from `from` on.
    fn sum(&mut self, from: usize) -> Option<()> {
        let sum = crc32(0, self.0.get(from..self.1)?);
        self.put(&sum.to_be_bytes())
    }
}

/// How many bytes [`write`] needs.
#[must_use]
pub const fn size(w: usize, h: usize) -> usize {
    // Signature, head and end; then the one chunk of pixels, with the head and the sum of its stream.
    8 + 25 + 12 + 12 + 2 + 5 + (1 + w.div_ceil(8)) * h + 4
}

/// Writes the file: how many bytes, or `None` if they do not fit, or are more than one block may have. `bits` are 32
/// dots of row `y` from word `w` on, black as ones from the left; what is right of the picture does not matter.
pub fn write(w: usize, h: usize, bits: impl Fn(usize, usize) -> u32, out: &mut [u8]) -> Option<usize> {
    let stride = w.div_ceil(8);
    let len = u16::try_from((1 + stride) * h).ok().filter(|n| *n > 0)?;
    let mut o = Out(out, 0);
    o.put(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR")?;
    o.put(&(w as u32).to_be_bytes())?;
    o.put(&(h as u32).to_be_bytes())?;
    // One bit for a grey, nothing special.
    o.put(&[1, 0, 0, 0, 0])?;
    o.sum(12)?;
    o.put(&(u32::from(len) + 11).to_be_bytes())?;
    let from = o.1;
    o.put(b"IDAT\x78\x01\x01")?;
    o.put(&len.to_le_bytes())?;
    o.put(&(!len).to_le_bytes())?;
    let (mut a, mut b) = (1, 0);
    for y in 0..h {
        for x in 0..=stride {
            // Each row begins with how it is written: as it is. White is a one here.
            let byte = match x.checked_sub(1) {
                None => 0,
                Some(x) => {
                    let beyond = if 8 * x + 8 > w { 0xff >> (w % 8) } else { 0 };
                    !(bits(x / 4, y).to_be_bytes()[x % 4]) | beyond
                }
            };
            a = (a + u32::from(byte)) % 65_521;
            b = (b + a) % 65_521;
            o.put(&[byte])?;
        }
    }
    o.put(&(b << 16 | a).to_be_bytes())?;
    o.sum(from)?;
    o.put(b"\0\0\0\0IEND\xae\x42\x60\x82")?;
    Some(o.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hand_image::{Decoder, Options, Placement, Scaler, Step, Target};
    use hand_stream::StreamRing;

    /// What our own reader makes of it, as greys.
    fn read(file: &[u8], w: usize, h: usize) -> Vec<u8> {
        let (mut grey, mut lines) = (vec![7; w * h], vec![0; 4096]);
        let to = Target { buf: &mut grey, stride: w, x: 0, y: 0 };
        let mut to = Scaler::new(&mut lines, Placement::fit(w as u16, h as u16), to).unwrap();
        let (mut ring, mut arena) = (vec![0; 16 * 1024], vec![0; 64 * 1024]);
        let mut from = StreamRing::new(&mut ring);
        from.reset(Some(file.len() as u64));
        let mut d = Decoder::new(&mut arena, Options { background: [255; 3] });
        loop {
            match d.step(&mut from, &mut to).unwrap() {
                Step::Done => break,
                Step::Progress => {}
                Step::NeedData(_) => {
                    let s = from.space(1, 16 * 1024).unwrap();
                    let at = s.target as usize;
                    let n = s.buf.len().min(file.len() - at);
                    s.buf[..n].copy_from_slice(&file[at..at + n]);
                    let t = s.target;
                    from.wrote(t, n);
                }
            }
        }
        drop(to);
        grey
    }

    #[test]
    fn what_was_written_is_read_again() {
        for (w, h) in [(1, 1), (8, 3), (31, 5), (33, 40), (192, 144), (144, 192)] {
            let bits = |x: usize, y: usize| (x as u32 + 3).wrapping_mul(0x9E37_79B9).rotate_left(y as u32 * 7);
            let mut out = vec![0; size(w, h)];
            assert_eq!(write(w, h, bits, &mut out), Some(out.len()), "{w}");
            let grey = read(&out, w, h);
            for y in 0..h {
                for x in 0..w {
                    let black = bits(x / 32, y) & 1 << (31 - x % 32) != 0;
                    assert_eq!(grey[y * w + x], if black { 0 } else { 255 }, "{w}: {x} {y}");
                }
            }
            assert_eq!(write(w, h, bits, &mut out[1..]), None);
        }
        assert_eq!(write(8, 40_000, |_, _| 0, &mut vec![0; 90_000]), None);
    }
}
