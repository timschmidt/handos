//! `cargo xtask soak`: random but repeatable input for everything that reads outside data, to find crashes, hangs and
//! memory without a bound. The work is done by the program `hand-soak`, one process for each target, so that a target
//! that hangs or overruns its stack takes no other with it.
use anyhow::{Context, bail, ensure};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Processes at the same time, if `--jobs` does not say otherwise. The PC is there for others too.
const MOST: usize = 3;
/// A process may overrun its time by this much: one case that is just not a hang, and the samples.
const GRACE: Duration = Duration::from_secs(120);
/// A target that fails is started again after the case, this often.
const AGAIN: usize = 20;
const HANGS: i32 = 40;

struct Plan {
    minutes: f64,
    seed: u64,
    only: Vec<String>,
}

fn plan(args: &[&str]) -> anyhow::Result<Plan> {
    // The day is a new seed every day, and the same one for whoever repeats it today.
    let days = std::time::SystemTime::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs() / 86_400);
    let mut p = Plan { minutes: 1.0, seed: days, only: Vec::new() };
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match *a {
            "--seed" => p.seed = rest.next().and_then(|s| s.parse().ok()).context("--seed needs a number")?,
            a if a.starts_with('-') => bail!("unknown option {a}"),
            a => match a.parse() {
                Ok(m) => p.minutes = m,
                Err(_) => p.only.push(a.into()),
            },
        }
    }
    ensure!(p.minutes > 0.0 && p.minutes <= 24.0 * 60.0, "the time is in minutes, up to a day");
    Ok(p)
}

/// One kind of failure of a target: all cases that end at the same place.
struct Fault {
    case: u64,
    times: usize,
    text: String,
}

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    let (jobs, args) = crate::gate::jobs(args)?;
    let plan = plan(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
    let jobs = jobs.unwrap_or(MOST);
    crate::gate::stand_back();
    let program = build(jobs)?;
    let list = Command::new(&program).arg("list").output().context("start hand-soak")?;
    let all: Vec<String> = String::from_utf8(list.stdout)?.lines().map(Into::into).collect();
    if let Some(n) = plan.only.iter().find(|n| !all.contains(n)) {
        bail!("no target {n}. There are:\n{}", all.join("\n"));
    }
    let names: Vec<_> = all.into_iter().filter(|n| plan.only.is_empty() || plan.only.contains(n)).collect();
    let folder = crate::gate::target().join("soak");
    std::fs::create_dir_all(&folder)?;
    let lanes = jobs.min(names.len());
    let each = Duration::from_secs_f64((plan.minutes * 60.0 * lanes as f64 / names.len() as f64).max(1.0));
    println!("{} targets, {:.0} s each, {lanes} at the same time, seed {}", names.len(), each.as_secs_f64(), plan.seed);

    let (next, faulty) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..lanes {
            s.spawn(|| {
                while let Some(name) = names.get(next.fetch_add(1, Relaxed)) {
                    match target(&program, &folder, name, plan.seed, each) {
                        Ok(true) => {}
                        Ok(false) => faulty.lock().expect("no panic").push(name.clone()),
                        Err(e) => {
                            println!("{name:<16} NOT RUN: {e:#}");
                            faulty.lock().expect("no panic").push(name.clone());
                        }
                    }
                }
            });
        }
    });
    let faulty = faulty.into_inner().expect("no panic");
    ensure!(
        faulty.is_empty(),
        "seed {}: {} of {} targets failed: {}",
        plan.seed,
        faulty.len(),
        names.len(),
        faulty.join(", ")
    );
    println!("seed {}: nothing found", plan.seed);
    Ok(())
}

fn build(jobs: usize) -> anyhow::Result<PathBuf> {
    let out = Command::new("cargo")
        .args(["build", "--quiet", "--package", "hand-soak", "--message-format", "json-render-diagnostics"])
        .args(["--jobs", &jobs.to_string()])
        .current_dir(crate::gate::root())
        .stderr(Stdio::inherit())
        .output()?;
    ensure!(out.status.success(), "hand-soak does not build");
    // Another tree may use the same folder for its results, so cargo says where the program is.
    let text = String::from_utf8(out.stdout)?;
    let of = |l: &str| Some(serde_json::from_str::<serde_json::Value>(l).ok()?["executable"].as_str()?.into());
    text.lines().filter_map(of).next_back().context("cargo names no program")
}

/// Runs one target for its time, and says what it found. True if that is nothing.
fn target(program: &Path, folder: &Path, name: &str, seed: u64, time: Duration) -> anyhow::Result<bool> {
    let start = Instant::now();
    let place = folder.join(format!("{name}.case"));
    let mut faults: BTreeMap<String, Fault> = BTreeMap::new();
    let (mut first, mut last, mut cases) = (0, String::new(), 0);
    for _ in 0..AGAIN {
        let left = time.saturating_sub(start.elapsed()).as_secs();
        if first > 0 && left == 0 {
            break;
        }
        let log = folder.join(format!("{name}.log"));
        let mut child = Command::new(program)
            .args([name, &seed.to_string(), &first.to_string(), &left.max(1).to_string()])
            .arg(&place)
            .env("RUST_BACKTRACE", "0")
            .stdout(std::fs::File::create(&log)?)
            .stderr(std::fs::File::options().append(true).open(&log)?)
            .spawn()?;
        let limit = Instant::now() + Duration::from_secs(left) + GRACE;
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break Some(s);
            }
            if Instant::now() > limit {
                child.kill()?;
                child.wait()?;
                break None;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let text = String::from_utf8_lossy(&std::fs::read(&log)?).into_owned();
        let number = std::fs::read(&place).ok().and_then(|b| b.try_into().ok()).map(u64::from_le_bytes);
        if status.is_some_and(|s| s.success()) {
            last = text.lines().last().unwrap_or("").into();
            cases += number.map_or(0, |n| n + 1 - first);
            break;
        }
        let number = number.with_context(|| format!("it failed before its first case: {}", text.trim()))?;
        cases += number + 1 - first;
        let what = match status {
            None => "killed: it overran its time".into(),
            Some(s) if s.code() == Some(HANGS) => "hangs".into(),
            Some(s) => place_of(&text).unwrap_or_else(|| format!("{s}")),
        };
        let fault = faults.entry(what).or_insert(Fault { case: number, times: 0, text });
        fault.times += 1;
        first = number + 1;
    }
    std::fs::remove_file(&place).ok();
    if faults.is_empty() {
        println!("{name:<16} {last}");
        return Ok(true);
    }
    let mut out = format!("{name:<16} FAILED, {} faults in {cases} cases\n", faults.len());
    for (what, f) in &faults {
        let file = folder.join(format!("{name}-{seed}-{}.bin", f.case));
        // Only writes the input: the case itself fails again, which is as it should be.
        let again = Command::new(program)
            .args([name, &seed.to_string(), &f.case.to_string()])
            .arg(&file)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        let sure = if again.success() { ", but NOT when repeated alone" } else { "" };
        out += &format!("  {what}\n    {} times, first in case {}{sure}\n", f.times, f.case);
        f.text.lines().filter(|l| !l.trim().is_empty()).take(6).for_each(|l| out += &format!("    | {l}\n"));
        out += &format!("    again: cargo run -p hand-soak -- {name} {seed} {}\n", f.case);
        out += &format!("    input: {}\n", file.display());
    }
    print!("{out}");
    Ok(false)
}

/// The place of a panic, which tells one fault from another.
fn place_of(text: &str) -> Option<String> {
    let l = text.lines().find(|l| l.contains("panicked at "))?;
    Some(format!("panic at {}", l.split_once("panicked at ")?.1.trim_end_matches(':')))
}

#[test]
fn faults_and_arguments() {
    let t = "\nthread 'main' (12) panicked at crates/a/src/b.rs:3:4:\nattempt to add with overflow\n";
    assert_eq!(place_of(t).as_deref(), Some("panic at crates/a/src/b.rs:3:4"));
    assert_eq!(place_of("Killed"), None);
    let p = plan(&["2.5", "--seed", "7", "otp"]).unwrap();
    assert_eq!((p.minutes, p.seed, &p.only[..]), (2.5, 7, &["otp".to_string()][..]));
    assert!(plan(&["0"]).is_err() && plan(&["--seed"]).is_err() && plan(&["--x"]).is_err());
}
