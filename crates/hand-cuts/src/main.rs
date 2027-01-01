//! `cargo xtask cuts` starts it: power cuts in every store, and how many there were.
use hand_cuts::{ALL, Count, Entry};
use std::process::ExitCode;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const HELP: &str = "\
hand-cuts [COUNT] [NAME...] [--seed N] [--jobs N]   at least COUNT power cuts in each store
hand-cuts list                                      the names of the stores
";
/// A store is cut in so many pieces of work that begin with seeds of their own, each on one thread.
const SHARES: u64 = 8;

struct Plan {
    count: u64,
    seed: u64,
    jobs: usize,
    only: Vec<String>,
}

fn plan(args: impl Iterator<Item = String>) -> Result<Plan, String> {
    let mut p = Plan { count: 10_000, seed: 1, jobs: 4, only: Vec::new() };
    let mut args = args.peekable();
    while let Some(a) = args.next() {
        let mut number = || args.next().and_then(|n| n.parse().ok()).ok_or(format!("{a} needs a number"));
        match a.as_str() {
            "--seed" => p.seed = number()?,
            "--jobs" => p.jobs = number()?.clamp(1, 256) as usize,
            _ => match a.parse() {
                Ok(n) => p.count = n,
                Err(_) if ALL.iter().any(|e| e.name == a) => p.only.push(a),
                Err(_) => return Err(format!("no store is called {a}")),
            },
        }
    }
    Ok(p)
}

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("list") {
        ALL.iter().for_each(|e| println!("{}", e.name));
        return ExitCode::SUCCESS;
    }
    let p = match plan(std::env::args().skip(1)) {
        Ok(p) => p,
        Err(e) => {
            eprint!("{e}\n{HELP}");
            return ExitCode::from(2);
        }
    };
    let stores: Vec<&Entry> = ALL.iter().filter(|e| p.only.is_empty() || p.only.iter().any(|n| n == e.name)).collect();
    let todo = Mutex::new(stores.iter().flat_map(|e| (0..SHARES).map(move |i| (*e, i))));
    // For each store: what it has come to, how many shares are missing, and the time that they took.
    let sums =
        Mutex::new(stores.iter().map(|e| (e.name, Count::default(), SHARES, Duration::ZERO)).collect::<Vec<_>>());
    let start = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..p.jobs {
            // A whole system lies on the stack, more than once where it is moved.
            let thread = std::thread::Builder::new().stack_size(64 << 20);
            let work = || {
                loop {
                    let Some((e, i)) = todo.lock().expect("no panic").next() else { return };
                    let (start, seed) = (Instant::now(), p.seed.wrapping_add(i));
                    let least = p.count.div_ceil(SHARES);
                    // Where it was is printed by whoever panics.
                    let Ok(c) = std::panic::catch_unwind(|| (e.run)(e.name, seed, least)) else { continue };
                    let mut sums = sums.lock().expect("no panic");
                    let sum = sums.iter_mut().find(|s| s.0 == e.name).expect("it is in the list");
                    sum.1 += c;
                    (sum.2, sum.3) = (sum.2 - 1, sum.3 + start.elapsed());
                    if sum.2 == 0 {
                        let Count { cuts, ahead, twice } = sum.1;
                        let s = sum.3.as_secs_f32();
                        println!("{:24}{cuts:8} cuts, {ahead:7} done all the same, {twice:6} twice, {s:6.0} s", e.name);
                    }
                }
            };
            thread.spawn_scoped(s, work).expect("a thread");
        }
    });
    let sums = sums.into_inner().expect("no panic");
    let all: u64 = sums.iter().map(|s| s.1.cuts).sum();
    let bad: Vec<&str> = sums.iter().filter(|s| s.2 > 0).map(|s| s.0).collect();
    println!("{all} cuts in {} stores, {:.0} s, seed {}", sums.len(), start.elapsed().as_secs_f32(), p.seed);
    if bad.is_empty() {
        println!("nothing that was confirmed is lost, and nothing is half there");
        ExitCode::SUCCESS
    } else {
        println!("FAILED: {}", bad.join(", "));
        ExitCode::FAILURE
    }
}
