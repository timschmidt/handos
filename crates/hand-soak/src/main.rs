//! Random but repeatable input for everything that reads outside data. `cargo xtask soak` starts it, one process for
//! each target, so that a hang or a stack that is too small takes only one with it.
//!
//! A program for the PC, not a library: it uses `std`, allocates, and has a few lines of `unsafe` to count memory.
//! It is built like the tests, with checks for overflow.
//!
//! A case has a target, a seed and a number, and is the same every time, as long as the samples stay the same: a
//! sample from the crate's own tests, damaged in a few places or put together from two. Most bodies are those of the
//! fuzz targets and tests that the crates have.
mod card;
mod damage;
mod files;
mod json;
mod memory;
mod mesh;
mod net;
mod others;
mod records;
mod samples;
mod targets;

// For `json`.
use json::{alloc, runtime, value, value::Value};
extern crate self as rune;

use std::io::Write;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// What reads the data. It must come back, whatever the data is; panics are the faults looked for.
pub struct Target {
    pub name: &'static str,
    /// Sound inputs to start from.
    pub samples: fn() -> Vec<Vec<u8>>,
    /// Longest input.
    pub most: usize,
    /// Words that mean something in this format.
    pub words: &'static [&'static [u8]],
    pub run: fn(&[u8]),
}

/// A case may take this long. The slowest sound inputs take a tenth of it, on a PC that has other work as well.
const LONGEST: Duration = Duration::from_secs(10);

/// Since when the present case runs, in milliseconds after the start, and its number.
static SINCE: AtomicU64 = AtomicU64::new(u64::MAX);
static CASE: AtomicU64 = AtomicU64::new(0);

/// Told to `cargo xtask soak` by the end of the process.
const HANGS: i32 = 40;

const HELP: &str = "\
hand-soak list
hand-soak TARGET SEED FIRST SECONDS PROGRESS   cases from number FIRST on
hand-soak TARGET SEED CASE [FILE]              one case; writes its input to FILE
hand-soak TARGET --file FILE                   one input
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let all = targets::all();
    if args == ["list"] {
        all.iter().for_each(|t| println!("{}", t.name));
        return;
    }
    let target = args.first().and_then(|n| all.iter().find(|t| t.name == *n));
    let Some(target) = target else {
        eprint!("{HELP}");
        std::process::exit(2);
    };
    let n = |i: usize| args.get(i).and_then(|a| a.parse::<u64>().ok());
    match (args.len(), n(1), n(2), n(3)) {
        (3, None, ..) if args[1] == "--file" => {
            let data = std::fs::read(args[2]).expect("the file");
            watch();
            case(target, 0, &data);
        }
        (5, Some(seed), Some(first), Some(seconds)) => many(target, seed, first, Duration::from_secs(seconds), args[4]),
        (3 | 4, Some(seed), Some(number), _) => {
            let data = damage::input(target, &(target.samples)(), seed, number);
            if let Some(file) = args.get(3) {
                std::fs::write(file, &data).expect("write the file");
            }
            println!("{} bytes", data.len());
            watch();
            case(target, number, &data);
            println!("came back; {} KB at most", memory::most() >> 10);
        }
        _ => {
            eprint!("{HELP}");
            std::process::exit(2);
        }
    }
}

fn case(target: &Target, number: u64, data: &[u8]) {
    CASE.store(number, Relaxed);
    memory::start();
    SINCE.store(clock(), Relaxed);
    (target.run)(data);
    SINCE.store(u64::MAX, Relaxed);
}

fn many(target: &Target, seed: u64, first: u64, time: Duration, progress: &str) {
    let samples = (target.samples)();
    assert!(!samples.is_empty(), "no samples");
    // A process that is killed or runs out of stack cannot say where it was.
    let place = std::fs::File::create(progress).expect("the file for the progress");
    let start = Instant::now();
    watch();
    let (mut n, mut slowest) = (first, (Duration::ZERO, 0));
    while start.elapsed() < time {
        place.write_all_at(&n.to_le_bytes(), 0).expect("the progress");
        let data = damage::input(target, &samples, seed, n);
        let start = Instant::now();
        case(target, n, &data);
        slowest = slowest.max((start.elapsed(), n));
        n += 1;
    }
    let ms = slowest.0.as_secs_f32() * 1000.0;
    println!("{} cases, slowest {ms:.0} ms (case {}), {} KB", n - first, slowest.1, memory::most() >> 10);
    std::io::stdout().flush().expect("the output");
}

fn clock() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Processor time of this process in milliseconds, or nothing where the system does not tell.
fn worked() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/schedstat").ok()?;
    Some(text.split(' ').next()?.parse::<u64>().ok()? / 1_000_000)
}

/// Ends the process when a case does not come back. On a PC with much to do a case can stand still for seconds, so it
/// is the time at work that counts, and only a very long wait by itself.
fn watch() {
    clock();
    std::thread::spawn(|| {
        // The case last looked at, and the work done when it was first seen.
        let mut seen = (u64::MAX, 0);
        #[cfg(unix)]
        let parent = std::os::unix::process::parent_id();
        loop {
            std::thread::sleep(Duration::from_millis(100));
            // Whoever started it is gone, and may start another one for the same files.
            #[cfg(unix)]
            if std::os::unix::process::parent_id() != parent {
                std::process::exit(0);
            }
            let since = SINCE.load(Relaxed);
            let waited = clock().saturating_sub(since);
            let work = worked();
            if seen.0 != since {
                seen = (since, work.unwrap_or(0));
            }
            let work = work.map_or(waited, |w| w - seen.1);
            let longest = LONGEST.as_millis() as u64;
            if waited > longest && work > longest || waited > 10 * longest {
                eprintln!("case {} did not come back after {waited} ms, {work} of them at work", CASE.load(Relaxed));
                std::process::exit(HANGS);
            }
        }
    });
}
