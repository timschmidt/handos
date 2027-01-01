//! The device does other things between two steps of a decoder, so no step may
//! take long, whatever the file says: here in pixels delivered and bytes read
//! per step, for every format, with files that unpack to far more than they
//! are. And the size that a header may claim.

use hand_image::{
    ByteSource, Decoder, Error, Flow, Frame, MAX_PIXELS, MAX_PIXELS_JPEG, Options, Orient, Rgb, RowSink, SliceSource,
    Step, Unsupported,
};

#[derive(Default)]
struct Count {
    rows: u64,
    px: u64,
    step: u64,
}

impl RowSink for Count {
    fn wanted(&self, _: u32, _: u32, _: Orient) -> (u32, u32) {
        (128, 128)
    }
    fn begin(&mut self, _: &Frame) {}
    fn row(&mut self, _: u32, px: &[Rgb]) -> Flow {
        self.rows += 1;
        self.px += px.len() as u64;
        self.step += px.len() as u64;
        Flow::Continue
    }
}

/// Outcome, pixels delivered, most of them in one step.
fn run(data: &[u8]) -> (Result<(), Error>, u64, u64) {
    let mut mem = vec![0u8; 64 * 1024];
    let mut dec = Decoder::new(&mut mem, Options::default());
    let (mut src, mut sink) = (SliceSource::ring(data, 16 * 1024), Count::default());
    let mut most = 0;
    let r = loop {
        sink.step = 0;
        let at = src.position();
        let r = dec.step(&mut src, &mut sink);
        most = most.max(sink.step);
        assert!(src.position() - at <= 16 * 1024);
        match r {
            Ok(Step::Done) => break Ok(()),
            Ok(Step::Progress) => {}
            Ok(Step::NeedData(n)) => {
                src.trickle(n.max(8 * 1024));
            }
            Err(e) => break Err(e),
        }
    };
    (r, sink.px, most)
}

fn bmp_rle(w: u32, h: u32, data: &[u8]) -> Vec<u8> {
    let mut v = b"BM".to_vec();
    for x in [54 + 1024 + data.len() as u32, 0, 54 + 1024, 40, w, h, 1 | 8 << 16, 1, data.len() as u32, 0, 0, 256, 0] {
        v.extend(x.to_le_bytes());
    }
    v.extend([0x40; 1024]);
    v.extend(data);
    v
}

fn qoi(w: u32, h: u32, runs: usize) -> Vec<u8> {
    let mut v = b"qoif".to_vec();
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([3, 0]);
    v.extend(vec![0xFD; runs]);
    v
}

fn gif(w: u16, h: u16) -> Vec<u8> {
    let mut v = b"GIF89a".to_vec();
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.extend([0, 0, 0, 0x2C, 0, 0, 0, 0]);
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.extend([0, 8]);
    // Codes that each stand for one pixel more than the last: 4,000 of them
    // are eight million pixels.
    let (mut bits, mut n, mut size, mut data) = (0u32, 0, 9, Vec::new());
    for code in [256, 0].into_iter().chain(258..4096) {
        bits |= code << n;
        n += size;
        while n >= 8 {
            data.push(bits as u8);
            bits >>= 8;
            n -= 8;
        }
        // The decoder's table is one entry behind.
        if code >= 258 && code + 1 == 1 << size && size < 12 {
            size += 1;
        }
    }
    data.push(bits as u8);
    for c in data.chunks(255) {
        v.push(c.len() as u8);
        v.extend(c);
    }
    v
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\x0DIHDR".to_vec();
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 0, 0, 0, 0, 0, 0, 0, 0]);
    v
}

/// A picture of the fuzz corpus, without the byte that selects how it is fed.
fn seed(name: &str) -> Vec<u8> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/corpus/decode/seed-");
    std::fs::read(format!("{dir}{name}")).unwrap().split_off(1)
}

fn jpeg(w: u16, h: u16, sof: u8) -> Vec<u8> {
    let mut d = seed("j_odd_420.jpg");
    let i = d.windows(2).position(|x| x == [0xFF, 0xC0]).unwrap();
    d[i + 1] = sof;
    d[i + 5..i + 7].copy_from_slice(&h.to_be_bytes());
    d[i + 7..i + 9].copy_from_slice(&w.to_be_bytes());
    d
}

/// 16 rows of the widest picture that fits the memory.
const MOST: u64 = 16 * 21_845;

#[test]
fn regress_no_step_is_long() {
    // A BMP "move" goes 255 rows down in four bytes: they were one step.
    let down = [0, 2, 9, 255].repeat(100);
    let files = [
        ("bmp", bmp_rle(16_000, 2_000, &down)),
        ("bmp end", bmp_rle(16_000, 2_000, &[0, 1])),
        ("qoi", qoi(16_000, 6_000, 300_000)),
        ("gif", gif(8_000, 12_000)),
        ("jpeg", jpeg(16_000, 16_000, 0xC0)),
        ("real png", seed("p_gray16.png")),
    ];
    for (name, d) in &files {
        let (r, px, most) = run(d);
        println!("{name}: {r:?}, {px} pixels, at most {most} in a step");
        assert!(px > 0, "{name}");
        assert!(most <= MOST, "{name}: {most} pixels in one step");
    }
}

#[test]
fn a_claim_beyond_any_picture_is_refused() {
    let too_many = Err(Error::Unsupported(Unsupported::Pixels));
    // A 200 MP camera.
    const { assert!(MAX_PIXELS_JPEG > 16_320 * 12_240) };
    for (name, d) in [
        ("baseline", jpeg(26_982, 29_039, 0xC0)),
        ("progressive", jpeg(26_982, 29_039, 0xC2)),
        ("png", png(10_001, 10_000)),
        ("gif", gif(10_001, 10_000)),
        ("bmp", bmp_rle(10_001, 10_000, &[0, 1])),
        ("qoi", qoi(10_001, 10_000, 9)),
    ] {
        let (r, px, _) = run(&d);
        assert_eq!((r, px), (too_many, 0), "{name}");
    }
    // At the limit they are pictures (cut short here).
    assert_eq!(MAX_PIXELS, 100_000_000);
    for d in [jpeg(16_384, 16_384, 0xC0), qoi(10_000, 10_000, 9), gif(10_000, 10_000)] {
        assert_ne!(run(&d).0, too_many);
    }
}

/// Every format cut short ends at once, with what it had.
#[test]
fn the_end_of_the_file_ends_every_format() {
    for d in [qoi(10_000, 10_000, 400), gif(9_000, 11_000), jpeg(16_000, 16_000, 0xC0)] {
        let (r, px, _) = run(&d);
        assert!(matches!(r, Err(Error::Truncated | Error::Corrupt)), "{r:?}");
        assert!(px < 40_000_000, "{px} pixels");
    }
}
