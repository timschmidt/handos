//! One-shot measurements of the heavy parts, for the estimates in the plan:
//! `measure WHAT` on the console, in builds with the feature `measure`.
use crate::memory;
use core::hint::black_box;
use embassy_time::Instant;
use esp_hal::rng::Rng;
use hand_map::{draw, format};
use hand_rns::stamp::{LinkKeys, LinkSearch, Search, Sha256, Software, Work};
use hand_term::{Cell, F4X8, F6X12, Look, Marked, Memory, Terminal, cells_for};
use hand_vault::{Block, kdf::Cost, lock};

/// What HANDOS_MAP named at build time, else nothing.
const MAP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/test.hmap"));

pub struct Dice;

impl hand_rns::Random for Dice {
    fn fill(&mut self, out: &mut [u8]) {
        Rng::new().read(out);
    }
}

impl hand_vault::Random for Dice {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), hand_vault::NoRandom> {
        // Good enough for a stopwatch, not for a real code.
        Rng::new().read(out);
        Ok(())
    }
}

/// Runs on a stack in PSRAM, on core 0, and keeps the console waiting.
pub fn run(what: &str) {
    match what {
        "vault" => vault(),
        "sha" => sha(),
        "curve" => curve(),
        "map" => map(),
        "term" => term(),
        "kem" => kem(),
        _ => println!("hand_error vault, sha, curve, map, term or kem"),
    }
}

fn us<T>(f: impl FnOnce() -> T) -> u64 {
    let start = Instant::now();
    black_box(f());
    start.elapsed().as_micros()
}

/// The example of RFC 9106, 5.3: the compiler for this chip has made mistakes
/// in this very code.
fn vault_is_right(blocks: &mut [Block]) -> bool {
    use argon2::{Algorithm, Argon2, AssociatedData, ParamsBuilder, Version};
    let mut params = ParamsBuilder::new();
    params.m_cost(32).t_cost(3).p_cost(4).data(AssociatedData::new(&[4; 12]).unwrap());
    let argon = Argon2::new_with_secret(&[3; 8], Algorithm::Argon2id, Version::V0x13, params.build().unwrap()).unwrap();
    let mut out = [0; 32];
    argon.hash_password_into_with_memory(&[1; 32], &[2; 16], &mut out, &mut blocks[..32]).unwrap();
    out == [
        0x0d, 0x64, 0x0d, 0xf5, 0x8d, 0x78, 0x76, 0x6c, 0x08, 0xc0, 0x37, 0xa3, 0x4a, 0x8b, 0x53, 0xc9, 0xd0, 0x1e,
        0xf0, 0x45, 0x2d, 0x75, 0xb6, 0x5e, 0xb5, 0x25, 0x20, 0xe9, 0x6b, 0x01, 0xe6, 0x59,
    ]
}

fn vault() {
    let blocks = memory::scratch::<[Block; 2048]>();
    // SAFETY: a block is an array of numbers.
    let blocks = unsafe { blocks.assume_init_mut() };
    println!("hand_measure argon2id_rfc9106_right={}", vault_is_right(blocks));
    for cost in [Cost { kib: 1024, passes: 1 }, Cost::UNLOCK] {
        let mut code = lock::NewCode::new(lock::Style::Pin, cost, &mut Dice).unwrap();
        let took = us(|| code.derive(b"270924", b"a device", blocks));
        println!("hand_measure argon2id kib={} passes={} ms={}", cost.kib, cost.passes, took / 1000);
    }
}

fn rate(name: &str, sha: &mut dyn Sha256) {
    // An announce ties the stamp to 90 bytes, a path request to fewer.
    let mut search: Search = Search::new(&[&[7; 90]], Work(255 * 256), &mut Dice);
    const N: u32 = 20_000;
    let took = us(|| search.step_on(sha, N));
    println!("hand_measure {name} hashes={N} us={took} per_second={}", u64::from(N) * 1_000_000 / took);
}

fn sha() {
    let Ok(mut unit) = crate::sha::UNIT.try_lock() else { return println!("hand_error the unit is in use") };
    let Some(unit) = unit.as_mut() else { return };
    let (mut a, mut b) = ([0x0123_4567; 8], [0x0123_4567; 8]);
    let block = core::array::from_fn(|i| i as u8);
    Software.compress(&mut a, &block);
    unit.compress(&mut b, &block);
    println!("hand_measure unit_agrees={}", a == b);
    rate("sha256_software", &mut Software);
    rate("sha256_unit", unit);
}

fn curve() {
    let took = us(|| LinkKeys::from_bytes([3; 32], [4; 32]));
    println!("hand_measure key_pair_x25519_and_ed25519 us={took}");
    let mut search = None;
    let took = us(|| search = Some(LinkSearch::new(&Default::default(), Work(255 * 256), &mut Dice)));
    println!("hand_measure link_search_start us={took}");
    let secret = x25519_dalek::StaticSecret::from([5; 32]);
    let theirs = x25519_dalek::PublicKey::from([9; 32]);
    println!("hand_measure x25519 us={}", us(|| secret.diffie_hellman(&theirs)));
    if let Some(s) = &mut search {
        const N: u32 = 160;
        let took = us(|| s.step(N));
        println!("hand_measure link_tries={N} us={took} per_second={}", u64::from(N) * 1_000_000 / took);
    }
}

/// Every level's 24 largest tiles, at each zoom that they serve.
fn map() {
    let Some(Ok(header)) = MAP.first_chunk().map(format::Header::decode) else {
        println!("hand_error built without a map");
        return;
    };
    let [out, mask] = memory::scratch::<[draw::Bitmap; 2]>().write([const { draw::Bitmap::WHITE }; 2]);
    let last = header.levels.iter().flatten().map(|l| l.zoom).max().unwrap_or(0);
    for l in header.levels.iter().flatten() {
        let mut largest = [(0, 0); 24];
        for i in 0..l.tiles() {
            let at = (l.directory + 4 * i) as usize;
            let Some(Ok((from, len))) = MAP.get(at..).and_then(|b| b.first_chunk()).map(|e| header.tile(e)) else {
                continue;
            };
            if len > largest[23].0 {
                largest[23] = (len, from as usize);
                largest.sort_unstable_by(|a, b| b.cmp(a));
            }
        }
        let deepest = if l.zoom == last { l.zoom + 3 } else { l.zoom };
        for zoom in l.zoom..=deepest {
            let deeper = zoom - l.zoom;
            let half = (1u16 << deeper) / 2;
            let (mut worst, mut sum, mut size) = (0, 0, 0);
            for (len, from) in largest.into_iter().filter(|t| t.0 > 0) {
                let part = draw::Part { deeper, x: half, y: half };
                let took = us(|| draw::draw(&MAP[from..from + len], zoom, part, out, mask));
                sum += took;
                if took > worst {
                    (worst, size) = (took, len);
                }
            }
            println!("hand_measure map zoom={zoom} worst_us={worst} its_bytes={size} mean_us={}", sum / 24);
        }
    }
}

fn term() {
    struct Room {
        cells: [Cell; cells_for(80, 40)],
        marks: [Marked; 64],
        history: [u8; 128 * 1024],
        bits: [u8; 40 * 320],
        flood: [u8; 8192],
    }
    let room = memory::scratch::<Room>();
    // SAFETY: written field by field here, before anything reads it.
    let room = unsafe {
        let r = room.as_mut_ptr();
        for i in 0..cells_for(80, 40) {
            (&raw mut (*r).cells).cast::<Cell>().add(i).write(Cell::BLANK);
        }
        for i in 0..64 {
            (&raw mut (*r).marks).cast::<Marked>().add(i).write(Marked::FREE);
        }
        (&raw mut (*r).history).write_bytes(0, 1);
        (&raw mut (*r).bits).write_bytes(0, 1);
        (&raw mut (*r).flood).write_bytes(0, 1);
        room.assume_init_mut()
    };
    let line = b"-rw-r--r-- 1 pi pi    4711 Dec 24 10:07 \x1b[1;34mlog.csv\x1b[m\r\n";
    for (cols, rows, face) in [(40, 24, &F6X12), (60, 37, &F4X8)] {
        let memory = Memory { cells: &mut room.cells, marks: &mut room.marks, history: &mut room.history };
        let mut t = Terminal::new(memory, cols, rows).unwrap();
        let fed = us(|| (0..200).for_each(|_| t.feed(line)));
        let mut out = hand_term::Bitmap::new(&mut room.bits, 240, 320).unwrap();
        let look = Look::new(face, 0, 0);
        let all = us(|| t.draw(hand_term::Rows::ALL, &look, &mut out));
        let _ = t.take_damage();
        t.feed(b"x");
        let one = us(|| {
            let rows = t.take_damage();
            t.draw(rows, &look, &mut out);
        });
        let speed = 200_000 * line.len() as u64 / fed;
        println!("hand_measure term {cols}x{rows} feed_kB_s={speed} full_draw_us={all} one_key_us={one}");
    }
    // What a host that never stops costs before the keys have their turn: as
    // much work as `hand_system::remote` allows, and the 8 KB that can wait.
    const WORK: u32 = 80_000;
    let floods: [(&str, &[u8]); 6] = [
        ("text", line),
        ("lines", b"y\r\n"),
        ("clear", b"\x1b[2J"),
        ("scroll", b"\x1b[65535S"),
        ("repeat", b"x\x1b[65535b"),
        ("insert", b"\x1b[4h\rx\x1b[65535b"),
    ];
    for (name, again) in floods {
        room.flood.iter_mut().zip(again.iter().cycle()).for_each(|(to, b)| *to = *b);
        let memory = Memory { cells: &mut room.cells, marks: &mut room.marks, history: &mut room.history };
        let mut t = Terminal::new(memory, 80, 28).unwrap();
        let (mut longest, mut of) = (0, (0, 0));
        for _ in 0..50 {
            let (mut work, mut took) = (WORK, 0);
            let time = us(|| took = t.feed_some(&room.flood, &mut work));
            if time > longest {
                (longest, of) = (time, (took, WORK - work));
            }
        }
        println!("hand_measure flood {name} longest_us={longest} bytes={} work={}", of.0, of.1);
    }
}

/// The post-quantum half of an SSH key exchange, as the client does it.
fn kem() {
    use ml_kem::{B32, DecapsulationKey, MlKem768, Seed, kem::Decapsulate};
    let (mut seed, mut m) = (Seed::default(), B32::default());
    Rng::new().read(&mut seed);
    Rng::new().read(&mut m);
    let mut cipher = None;
    let took = us(|| {
        let dk = DecapsulationKey::<MlKem768>::from_seed(seed);
        cipher = Some(dk.encapsulation_key().encapsulate_deterministic(&m));
    });
    println!("hand_measure mlkem768_keys_and_encapsulate us={took}");
    let Some((cipher, ours)) = cipher else { return };
    let mut same = false;
    let took = us(|| same = DecapsulationKey::<MlKem768>::from_seed(seed).decapsulate(&cipher) == ours);
    println!("hand_measure mlkem768_decapsulate us={took} same={same}");
}
