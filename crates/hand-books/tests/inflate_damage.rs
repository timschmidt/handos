//! DEFLATE blocks whose headers and codes cannot be: refused as damaged,
//! at the place where it shows, never read on (RFC 1951 §3.2; the streams
//! are written bit by bit here).

#[allow(dead_code)]
#[path = "../fuzz/src/lib.rs"]
mod bodies;

use bodies::inflate_pieces;
use hand_books::inflate::Error;

#[derive(Default)]
struct Bits(Vec<u8>, u32);

impl Bits {
    /// `n` bits of `v`, the lowest first.
    fn put(mut self, v: u32, n: u32) -> Bits {
        for i in 0..n {
            if self.1 == 0 {
                self.0.push(0);
            }
            *self.0.last_mut().unwrap() |= ((v >> i & 1) as u8) << self.1;
            self.1 = (self.1 + 1) % 8;
        }
        self
    }
    /// A Huffman code of `n` bits, the highest first.
    fn code(self, v: u32, n: u32) -> Bits {
        self.put(v.reverse_bits() >> (32 - n), n)
    }
    /// A last block with the fixed codes.
    fn fixed() -> Bits {
        Bits::default().put(1, 1).put(1, 2)
    }
    /// A last block with its own codes: `lens` for the code-length code
    /// (in the order 16, 17, 18, 0, 8, 7, …).
    fn dynamic(hlit: u32, hdist: u32, lens: &[u32]) -> Bits {
        let mut b = Bits::default().put(1, 1).put(2, 2).put(hlit - 257, 5).put(hdist - 1, 5);
        b = b.put(lens.len() as u32 - 4, 4);
        lens.iter().fold(b, |b, &l| b.put(l, 3))
    }
}

fn run(b: Bits, more: usize) -> Result<Vec<u8>, Error> {
    let mut z = b.0;
    z.resize(z.len() + more, 0);
    let whole = inflate_pieces(&z, z.len(), 4096, 32768);
    assert_eq!(whole, inflate_pieces(&z, 1, 7, 32768), "the pieces make a difference");
    whole
}

#[test]
fn blocks_that_cannot_be() {
    let fixed_a = || Bits::fixed().code(0x30 + 0x41, 8);
    for (what, b) in [
        ("287 literal codes", Bits::dynamic(287, 1, &[0; 4])),
        ("31 distance codes", Bits::dynamic(257, 31, &[0; 4])),
        ("a repeat of nothing", Bits::dynamic(257, 1, &[1, 1, 0, 0]).code(0, 1)),
        // 276 zeros for 258 lengths.
        ("more lengths than codes", Bits::dynamic(257, 1, &[0, 1, 1, 0]).code(1, 1).put(127, 7).code(1, 1).put(127, 7)),
        // 138 + 120 zeros: no code ends the block.
        ("no end of the block", Bits::dynamic(257, 1, &[0, 1, 1, 0]).code(1, 1).put(127, 7).code(1, 1).put(109, 7)),
        ("literal code 286", Bits::fixed().code(0xC0 + 6, 8)),
        ("distance code 30", fixed_a().code(1, 7).code(30, 5)),
        ("a distance before the start", fixed_a().code(1, 7).code(1, 5)),
        ("block type 3", Bits::default().put(1, 1).put(3, 2)),
    ] {
        assert_eq!(run(b, 64), Err(Error::Corrupt), "{what}");
    }
    // What is right next to it: codes 144 and 143, distance 1.
    let ok = fixed_a().code(1, 7).code(0, 5).code(0x190, 9).code(0xBF, 8).code(0, 7);
    assert_eq!(run(ok, 0).unwrap(), [0x41, 0x41, 0x41, 0x41, 144, 143]);
}

#[test]
fn blocks_cut_off() {
    let b = || Bits::dynamic(257, 1, &[0, 1, 1, 0]);
    for (what, b) in [
        ("in the block's head", Bits::default().put(1, 1).put(2, 2)),
        ("in the code lengths", b()),
        ("in a repeat", b().code(1, 1).put(127, 7).code(1, 1)),
        ("in a match", Bits::fixed().code(0x71, 8).code(1, 7)),
        ("before the block's end", Bits::fixed().code(0x71, 8)),
    ] {
        assert!(run(b, 0).is_err(), "{what}");
    }
}
