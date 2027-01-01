//! `cargo xtask soak`: random but repeatable input for everything that reads outside data, to find crashes, hangs and
//! memory without a bound. The work is done by the program `hand-soak`, one process for each target, so that a target
//! that hangs or overruns its stack takes no other with it.
//!
//! How far each target is stands in a file, so that `--go-on` takes up a long run after a stop, with the same program.
use anyhow::{Context, bail, ensure};
use serde_json::{Value, json};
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
const AGAIN: u64 = 20;
const HANGS: i32 = 40;
/// The longest run, in minutes: three days.
const LONGEST: f64 = 72.0 * 60.0;
/// So often it is written down how far a target is.
const NOTE: Duration = Duration::from_secs(10);

#[derive(Debug)]
struct Plan {
    minutes: f64,
    seed: u64,
    only: Vec<String>,
    /// Nothing of the above counts: it goes on with the run before.
    goes_on: bool,
}

fn plan(args: &[&str]) -> anyhow::Result<Plan> {
    // The day is a new seed every day, and the same one for whoever repeats it today.
    let days = std::time::SystemTime::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs() / 86_400);
    let mut p = Plan { minutes: 1.0, seed: days, only: Vec::new(), goes_on: false };
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match *a {
            "--seed" => p.seed = rest.next().and_then(|s| s.parse().ok()).context("--seed needs a number")?,
            "--go-on" => p.goes_on = true,
            a if a.starts_with('-') => bail!("unknown option {a}"),
            a => match a.parse() {
                Ok(m) => p.minutes = m,
                Err(_) => p.only.push(a.into()),
            },
        }
    }
    ensure!(!p.goes_on || args.len() == 1, "--go-on takes the time, the seed and the targets of the run before");
    ensure!(p.minutes > 0.0 && p.minutes <= LONGEST, "the time is in minutes, up to {LONGEST}: three days");
    Ok(p)
}

/// One kind of failure of a target: all cases that end at the same place.
#[derive(Clone, Debug, Default, PartialEq)]
struct Fault {
    case: u64,
    times: u64,
    text: String,
}

/// How far a target is.
#[derive(Clone, Debug, Default, PartialEq)]
struct Done {
    seconds: f64,
    /// The case to go on with.
    next: u64,
    /// Nothing is left to do.
    ended: bool,
    /// What the program said at last.
    last: String,
    faults: BTreeMap<String, Fault>,
}

/// A run, as it stands in the file.
#[derive(Clone, Debug, Default, PartialEq)]
struct Run {
    seed: u64,
    /// For each target.
    seconds: f64,
    targets: BTreeMap<String, Done>,
}

impl Run {
    fn to_json(&self) -> Value {
        let fault = |(what, f): (&String, &Fault)| json!([what, f.case, f.times, f.text]);
        let done = |d: &Done| {
            let faults: Vec<_> = d.faults.iter().map(fault).collect();
            json!({ "seconds": d.seconds, "next": d.next, "ended": d.ended, "last": d.last, "faults": faults })
        };
        let targets: BTreeMap<_, _> = self.targets.iter().map(|(n, d)| (n, done(d))).collect();
        json!({ "seed": self.seed, "seconds": self.seconds, "targets": targets })
    }

    fn from_json(v: &Value) -> Option<Self> {
        let text = |v: &Value| Some(v.as_str()?.to_owned());
        let fault =
            |f: &Value| Some((text(&f[0])?, Fault { case: f[1].as_u64()?, times: f[2].as_u64()?, text: text(&f[3])? }));
        let done = |(name, d): (&String, &Value)| {
            let faults = d["faults"].as_array()?.iter().map(fault).collect::<Option<_>>()?;
            let (seconds, next, ended) = (d["seconds"].as_f64()?, d["next"].as_u64()?, d["ended"].as_bool()?);
            Some((name.clone(), Done { seconds, next, ended, last: text(&d["last"])?, faults }))
        };
        let targets = v["targets"].as_object()?.iter().map(done).collect::<Option<_>>()?;
        Some(Self { seed: v["seed"].as_u64()?, seconds: v["seconds"].as_f64()?, targets })
    }
}

/// The run and the files that belong to it.
struct Desk {
    folder: PathBuf,
    run: Mutex<Run>,
}

impl Desk {
    fn program(&self) -> PathBuf {
        self.folder.join("hand-soak")
    }

    /// The number of the present case, which the program writes there.
    fn place(&self, name: &str) -> PathBuf {
        self.folder.join(format!("{name}.case"))
    }

    fn note(&self, name: &str, done: &Done) -> anyhow::Result<()> {
        let mut run = self.run.lock().expect("no panic");
        run.targets.insert(name.into(), done.clone());
        // Under another name first: a stop in between leaves the old one.
        let new = self.folder.join("run.json.new");
        std::fs::write(&new, run.to_json().to_string())?;
        Ok(std::fs::rename(new, self.folder.join("run.json"))?)
    }

    fn begin(plan: &Plan, jobs: usize) -> anyhow::Result<Self> {
        let folder = crate::gate::target().join("soak");
        std::fs::create_dir_all(&folder)?;
        let built = build(jobs)?;
        let list = Command::new(&built).arg("list").output().context("start hand-soak")?;
        let all: Vec<String> = String::from_utf8(list.stdout)?.lines().map(Into::into).collect();
        if let Some(n) = plan.only.iter().find(|n| !all.contains(n)) {
            bail!("no target {n}. There are:\n{}", all.join("\n"));
        }
        let names: Vec<_> = all.into_iter().filter(|n| plan.only.is_empty() || plan.only.contains(n)).collect();
        let seconds = (plan.minutes * 60.0 * jobs.min(names.len()) as f64 / names.len() as f64).max(1.0);
        let targets = names.into_iter().map(|n| (n, Done::default())).collect();
        let desk = Self { folder, run: Mutex::new(Run { seed: plan.seed, seconds, targets }) };
        // What a run that was stopped has left is not for this one.
        for name in desk.run.lock().expect("no panic").targets.keys() {
            std::fs::remove_file(desk.place(name)).ok();
        }
        // A copy, which stays the same while somebody builds. The old one may still run, so it is not written over.
        std::fs::remove_file(desk.program()).ok();
        std::fs::copy(built, desk.program())?;
        Ok(desk)
    }

    fn go_on() -> anyhow::Result<Self> {
        let folder = crate::gate::target().join("soak");
        let text = std::fs::read_to_string(folder.join("run.json")).context("there is no run to go on with")?;
        let run = serde_json::from_str(&text).ok().and_then(|v| Run::from_json(&v)).context("run.json is damaged")?;
        let desk = Self { folder, run: Mutex::new(run) };
        ensure!(desk.program().exists(), "the program of that run is gone");
        Ok(desk)
    }
}

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    let (jobs, args) = crate::gate::jobs(args)?;
    let plan = plan(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
    let jobs = jobs.unwrap_or(MOST);
    crate::gate::stand_back();
    let desk = if plan.goes_on { Desk::go_on()? } else { Desk::begin(&plan, jobs)? };
    let Run { seed, seconds, targets } = desk.run.lock().expect("no panic").clone();
    let lanes = jobs.min(targets.len());
    println!("{} targets, {seconds:.0} s each, {lanes} at the same time, seed {seed}", targets.len());
    if plan.goes_on {
        println!("{} of them are done", targets.values().filter(|d| d.ended).count());
    }

    let all: Vec<_> = targets.into_iter().collect();
    let (next, faulty) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..lanes {
            s.spawn(|| {
                while let Some((name, done)) = all.get(next.fetch_add(1, Relaxed)) {
                    match target(&desk, name, seed, seconds, done.clone()) {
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
    ensure!(faulty.is_empty(), "seed {seed}: {} of {} targets failed: {}", faulty.len(), all.len(), faulty.join(", "));
    println!("seed {seed}: nothing found");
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

/// The case that the program was at, or is.
fn case_at(place: &Path) -> Option<u64> {
    std::fs::read(place).ok().and_then(|b| b.try_into().ok()).map(u64::from_le_bytes)
}

/// Runs one target for the time that it has left, and says what was found. True if that is nothing.
fn target(desk: &Desk, name: &str, seed: u64, seconds: f64, mut done: Done) -> anyhow::Result<bool> {
    let (program, place) = (desk.program(), desk.place(name));
    // Further than the last note, if the run before was stopped. That case may not have come to its end.
    done.next = done.next.max(case_at(&place).unwrap_or(0));
    while !done.ended {
        let left = (seconds - done.seconds).round().max(1.0) as u64;
        let log = desk.folder.join(format!("{name}.log"));
        // Of the process before, which may have got further than this one will.
        std::fs::remove_file(&place).ok();
        let mut child = Command::new(&program)
            .args([name, &seed.to_string(), &done.next.to_string(), &left.to_string()])
            .arg(&place)
            .env("RUST_BACKTRACE", "0")
            .stdout(std::fs::File::create(&log)?)
            .stderr(std::fs::File::options().append(true).open(&log)?)
            .spawn()?;
        let (start, before, mut noted) = (Instant::now(), done.seconds, Instant::now());
        let limit = start + Duration::from_secs(left) + GRACE;
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break Some(s);
            }
            if Instant::now() > limit {
                child.kill()?;
                child.wait()?;
                break None;
            }
            if noted.elapsed() > NOTE {
                noted = Instant::now();
                done.seconds = before + start.elapsed().as_secs_f64();
                done.next = case_at(&place).unwrap_or(done.next);
                desk.note(name, &done)?;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        done.seconds = before + start.elapsed().as_secs_f64();
        let text = String::from_utf8_lossy(&std::fs::read(&log)?).into_owned();
        let number = case_at(&place);
        if status.is_some_and(|s| s.success()) {
            done.next = number.map_or(done.next, |n| n + 1);
            done.last = text.lines().last().unwrap_or("").into();
            done.ended = true;
        } else {
            let case = number.with_context(|| format!("it failed before its first case: {}", text.trim()))?;
            let what = match status {
                None => "killed: it overran its time".into(),
                Some(s) if s.code() == Some(HANGS) => "hangs".into(),
                Some(s) => place_of(&text).unwrap_or_else(|| format!("{s}")),
            };
            done.faults.entry(what).or_insert(Fault { case, times: 0, text }).times += 1;
            done.next = case + 1;
            let times: u64 = done.faults.values().map(|f| f.times).sum();
            done.ended = done.seconds >= seconds || times >= AGAIN;
        }
        desk.note(name, &done)?;
    }
    std::fs::remove_file(&place).ok();
    let Done { next: cases, last, faults, .. } = done;
    if faults.is_empty() {
        // The program counts only since its own start.
        let all =
            if last.starts_with(&format!("{cases} ")) { String::new() } else { format!("{cases} cases; at last ") };
        println!("{name:<16} {all}{last}");
        return Ok(true);
    }
    let mut out = format!("{name:<16} FAILED, {} faults in {cases} cases\n", faults.len());
    for (what, f) in &faults {
        let file = desk.folder.join(format!("{name}-{seed}-{}.bin", f.case));
        // Only writes the input: the case itself fails again, which is as it should be.
        let again = Command::new(&program)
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
    assert!(plan(&["4320"]).is_ok() && plan(&["4321"]).is_err());
    assert!(plan(&["--go-on"]).unwrap().goes_on && plan(&["--go-on", "5"]).is_err());
    assert!(plan(&["0"]).is_err() && plan(&["--seed"]).is_err() && plan(&["--x"]).is_err());
}

#[test]
fn a_run_is_read_as_it_was_written() {
    let fault = Fault { case: 7, times: 2, text: "a \"text\"\nof two lines".into() };
    let done = Done {
        seconds: 1.5,
        next: u64::MAX,
        ended: true,
        last: "x".into(),
        faults: BTreeMap::from([("panic at a".into(), fault)]),
    };
    let targets = BTreeMap::from([("otp".into(), done), ("gps".into(), Done::default())]);
    let run = Run { seed: 9, seconds: 60.0, targets };
    let text = run.to_json().to_string();
    assert_eq!(Run::from_json(&serde_json::from_str(&text).unwrap()), Some(run));
    assert_eq!(Run::from_json(&json!({ "seed": 1 })), None);
}
