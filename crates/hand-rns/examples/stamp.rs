//! Finds a stamp for a small device, on all cores of a PC:
//! `cargo run --release -p hand-rns --example stamp -- <job in hexadecimal>`.
//!
//! The device writes the job with [`Job::to_bytes`]. It holds no secret, and
//! the device checks the result with [`Job::accepts`].

use hand_rns::Random;
use hand_rns::stamp::{JOB, Job, Search};
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

struct System(std::fs::File);
impl Random for System {
    fn fill(&mut self, out: &mut [u8]) {
        self.0.read_exact(out).expect("random bytes");
    }
}

fn find<const N: usize>(job: Job<N>) -> [u8; N] {
    let (done, tries, start) = (AtomicBool::new(false), AtomicU64::new(0), Instant::now());
    let helpers = std::thread::available_parallelism().map_or(1, usize::from);
    let work = || {
        let mut rng = System(std::fs::File::open("/dev/urandom").expect("random bytes"));
        let mut search = Search::from(job.elsewhere(&mut rng));
        while !done.load(Ordering::Relaxed) {
            tries.fetch_add(1 << 16, Ordering::Relaxed);
            if let Some(s) = search.step(1 << 16) {
                done.store(true, Ordering::Relaxed);
                return Some(s);
            }
        }
        None
    };
    let found = std::thread::scope(|s| {
        let all: Vec<_> = (0..helpers).map(|_| s.spawn(work)).collect();
        all.into_iter().find_map(|h| h.join().expect("helper"))
    });
    let (n, t) = (tries.load(Ordering::Relaxed) as f64, start.elapsed().as_secs_f64());
    eprintln!("{:.1} million tries in {t:.2} s, {:.1} million a second", n / 1e6, n / 1e6 / t);
    found.expect("the search ends only with a result")
}

fn main() {
    let words: Vec<_> = std::env::args().skip(1).collect();
    let hex = |s: &String| -> Option<Vec<u8>> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
    };
    let job: Option<[u8; JOB]> = words.first().and_then(hex).and_then(|b| b.try_into().ok());
    let Some(job) = job else { return eprintln!("usage: stamp <job, {} hexadecimal digits>", 2 * JOB) };
    // The first byte is the length of the stamp.
    let stamp = match job[0] {
        14 => Job::from_bytes(&job).map(|j| find::<14>(j).to_vec()),
        16 => Job::from_bytes(&job).map(|j| find::<16>(j).to_vec()),
        32 => Job::from_bytes(&job).map(|j| find::<32>(j).to_vec()),
        _ => return eprintln!("not a job this program knows"),
    };
    match stamp {
        Ok(s) => println!("{}", s.iter().map(|b| format!("{b:02x}")).collect::<String>()),
        Err(e) => eprintln!("not a sound job: {e:?}"),
    }
}
