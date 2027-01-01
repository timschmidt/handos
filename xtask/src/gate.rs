//! `cargo xtask gate`: every check a change must pass, in this workspace and in the three apart from it.
//!
//! The steps are a small graph. What does not depend on each other and does not want the same build folder runs at
//! the same time, and all of it together has at most so many processes at work as `--jobs` says, with a low priority: the
//! PC is there for others too. A step ends as passed, as failed, or
//! as not checked, when the PC lacks a compiler or a program for it: that is never called passed.
pub mod outside;
mod parts;
mod private;
pub mod sizes;
mod small;
mod terms;
mod tests;

use anyhow::{Context, bail, ensure};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

/// Most steps at the same time. Each has a process of its own that needs no token.
const LANES: usize = 3;
/// The priority of everything that is started here: 19 is the lowest, 0 the usual.
const NICE: &str = "15";

/// How a step ended, with a remark for the list at the end.
enum End {
    Passed(String),
    Failed(String),
    /// Why it could not be checked.
    Not(String),
}

struct Step {
    name: &'static str,
    /// Steps with the same word wait for each other: cargo locks its build folder.
    room: &'static str,
    after: &'static [&'static str],
    run: fn(&Gate, &mut Log) -> anyhow::Result<End>,
}

/// What all steps share.
struct Gate {
    root: PathBuf,
    /// Logs and scratch files, `target/gate`.
    dir: PathBuf,
    tokens: Tokens,
    jobs: usize,
}

const STEPS: &[Step] = &[
    Step { name: "private", room: "", after: &[], run: private::step },
    Step { name: "terms", room: "", after: &[], run: terms::step },
    Step { name: "format", room: "", after: &[], run: parts::format },
    Step { name: "python", room: "", after: &[], run: parts::python },
    Step { name: "design", room: "", after: &[], run: parts::design },
    Step { name: "site", room: "", after: &[], run: parts::site },
    Step { name: "clippy", room: "main", after: &[], run: parts::clippy },
    Step { name: "build", room: "main", after: &["clippy"], run: tests::build },
    Step { name: "doc-tests", room: "main", after: &["build"], run: tests::docs },
    Step { name: "bits32", room: "main", after: &["build"], run: small::step },
    // The simulator's tests start the program of the step before.
    Step { name: "tests", room: "", after: &["build", "rune"], run: tests::run },
    Step { name: "made-files", room: "", after: &["clippy"], run: parts::made },
    Step { name: "rune", room: "rune", after: &[], run: parts::rune },
    Step { name: "rune-tests", room: "rune", after: &["rune"], run: parts::rune_tests },
    Step { name: "fw-clippy", room: "fw", after: &[], run: parts::fw_clippy },
    Step { name: "fw-images", room: "fw", after: &["fw-clippy"], run: parts::fw_images },
];

/// Half the cores: whoever works at the PC keeps the other half.
fn half() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get() / 2).max(1)
}

/// The load over the last five minutes, if it is more than the cores can carry.
fn overload() -> Option<f64> {
    let load: f64 = fs::read_to_string("/proc/loadavg").ok()?.split(' ').nth(1)?.parse().ok()?;
    (load > 2.0 * half() as f64).then_some(load)
}

/// Takes `--jobs N` out of the arguments.
pub fn jobs(args: &[&str]) -> anyhow::Result<(Option<usize>, Vec<String>)> {
    let (mut jobs, mut rest) = (None, Vec::new());
    let mut all = args.iter();
    while let Some(a) = all.next() {
        if *a == "--jobs" {
            let n = all.next().and_then(|n| n.parse().ok()).filter(|n| *n > 0);
            jobs = Some(n.context("--jobs needs a number above 0")?);
        } else {
            rest.push((*a).to_owned());
        }
    }
    Ok((jobs, rest))
}

/// Lowers the priority of this process, and so of all that it starts from now on.
pub fn stand_back() {
    let done = Command::new("renice").args(["-n", NICE, "-p", &std::process::id().to_string()]).output();
    // It fails also where the priority is lower already.
    if !done.is_ok_and(|o| o.status.success()) {
        eprintln!("the priority stays as it is");
    }
}

/// The steps of these names, or all. `tests` runs what `build` left behind: alone it would try the programs of an
/// earlier day and call the change good.
fn steps(only: &[&str]) -> Vec<&'static Step> {
    let is_wanted = |n| only.is_empty() || only.contains(&n);
    STEPS.iter().filter(|s| is_wanted(s.name) || s.name == "build" && is_wanted("tests")).collect()
}

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    of_this_tree(&std::env::current_dir()?)?;
    let (jobs, only) = jobs(args)?;
    let only: Vec<&str> = only.iter().map(String::as_str).collect();
    let jobs = jobs.unwrap_or_else(half);
    let lanes = (jobs / 2).clamp(1, LANES);
    if only == ["list"] {
        STEPS.iter().for_each(|s| println!("{}", s.name));
        return Ok(());
    }
    if let Some(what) = only.iter().find(|o| STEPS.iter().all(|s| s.name != **o)) {
        bail!("no step {what}: see cargo xtask gate list");
    }
    stand_back();
    println!("at most {jobs} jobs at the same time, {lanes} steps");
    let root = root().to_owned();
    let dir = target().join("gate");
    fs::create_dir_all(&dir)?;
    let gate = Gate { tokens: Tokens::new(&dir, jobs - lanes)?, root, dir, jobs };
    let mut waiting = steps(&only);
    let picked: Vec<_> = waiting.iter().map(|s| s.name).collect();
    let start = Instant::now();
    let mut ended: BTreeMap<&str, (End, Duration)> = BTreeMap::new();
    std::thread::scope(|scope| {
        let (tell, told) = channel();
        let mut busy: Vec<&Step> = Vec::new();
        while !waiting.is_empty() || !busy.is_empty() {
            let ready = |s: &&Step| {
                (s.room.is_empty() || busy.iter().all(|b| b.room != s.room))
                    && s.after.iter().all(|a| !picked.contains(a) || ended.contains_key(a))
            };
            if busy.len() < lanes
                && let Some(i) = waiting.iter().position(ready)
            {
                let step = waiting.remove(i);
                busy.push(step);
                let (tell, gate) = (tell.clone(), &gate);
                scope.spawn(move || {
                    let start = Instant::now();
                    let end = Log::new(gate, step.name).and_then(|mut log| (step.run)(gate, &mut log));
                    // The end of the receiver would mean that this thread is not awaited.
                    let _ = tell.send((step, end.unwrap_or_else(|e| End::Failed(format!("{e:#}"))), start.elapsed()));
                });
                continue;
            }
            let (step, end, took) = told.recv().expect("a step is at work");
            busy.retain(|b| b.name != step.name);
            println!("{}", line(step.name, &end, took));
            if let End::Failed(_) = end {
                let log = gate.log(step.name);
                println!("  the end of {}:", log.display());
                let text = fs::read(&log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
                let lines: Vec<_> = text.lines().collect();
                lines[lines.len().saturating_sub(40)..].iter().for_each(|l| println!("  | {l}"));
            }
            ended.insert(step.name, (end, took));
        }
    });
    println!("\n{:.0} s in all, the longest first:", start.elapsed().as_secs_f32());
    let mut all: Vec<_> = ended.iter().collect();
    all.sort_by_key(|(_, (_, took))| std::cmp::Reverse(*took));
    all.iter().for_each(|(name, (end, took))| println!("{}", line(name, end, *took)));
    let built = [target(), gate.root.join("fw/target")].iter().map(|d| size(d)).sum::<u64>() >> 30;
    if built > 30 {
        println!("build output is {built} GB: delete target and fw/target when nobody builds");
    }
    let count = |f: fn(&End) -> bool| all.iter().filter(|(_, (e, _))| f(e)).map(|(n, _)| **n).collect::<Vec<_>>();
    let (failed, not) = (count(|e| matches!(e, End::Failed(_))), count(|e| matches!(e, End::Not(_))));
    if let Some(load) = overload().filter(|_| !failed.is_empty()) {
        println!(
            "The PC has more to do than it can (load {load:.0}): some tests wait only seconds for other programs."
        );
    }
    ensure!(failed.is_empty(), "gate: failed: {}", failed.join(", "));
    match (not.is_empty(), only.is_empty()) {
        (true, true) => println!("gate: all checks passed"),
        (true, false) => println!("gate: these checks passed; the others did not run"),
        (false, _) => println!("gate: NOT COMPLETE, not checked: {}. The rest passed", not.join(", ")),
    }
    Ok(())
}

fn line(name: &str, end: &End, took: Duration) -> String {
    let (word, remark) = match end {
        End::Passed(r) => ("passed", r),
        End::Failed(r) => ("FAILED", r),
        End::Not(r) => ("NOT CHECKED", r),
    };
    format!("{name:12} {word:11} {:6.1} s  {remark}", took.as_secs_f32()).trim_end().to_owned()
}

/// The repository.
pub fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap_or(Path::new("."))
}

/// The root is compiled in. A program that was built in another working copy, which happens when two of them share a
/// target folder, would check that one and say that this one is good.
fn of_this_tree(here: &Path) -> anyhow::Result<()> {
    let tree = here.ancestors().find(|d| d.join(".git").exists());
    let same = |d: &Path| d.canonicalize().is_ok_and(|d| root().canonicalize().is_ok_and(|r| r == d));
    ensure!(
        tree.is_none_or(same),
        "this program was built in {}, not here: touch xtask/src/main.rs, and give each copy its own target folder",
        root().display()
    );
    Ok(())
}

#[test]
fn only_the_tree_it_was_built_in() {
    let dir = std::env::temp_dir().join(format!("handos-gate-{}", std::process::id()));
    fs::create_dir_all(dir.join("a/b")).unwrap();
    fs::write(dir.join("a/.git"), "gitdir: elsewhere").unwrap();
    assert!(of_this_tree(&dir.join("a/b")).is_err());
    assert!(of_this_tree(&root().join("xtask/src")).is_ok());
    fs::remove_dir_all(dir).unwrap();
}

/// Where cargo builds.
pub fn target() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root().join("target"), |d| root().join(d))
}

impl Gate {
    fn log(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.log"))
    }

    /// Runs tests that cargo starts itself. It would give them a thread for every core; here they get as many as there
    /// are tokens for, and the one that the step has.
    fn tests(&self, log: &mut Log, c: &mut Command) -> anyhow::Result<bool> {
        let more = if self.jobs > 1 { self.tokens.take((self.jobs / 2).max(1))? } else { 0 };
        let good = log.run(c.env("RUST_TEST_THREADS", (1 + more).to_string()));
        self.tokens.give(more)?;
        good
    }

    /// A program that shares the tokens. A workspace apart has its own compiler, which is not that of this command.
    fn program(&self, name: &str, folder: &str) -> Command {
        let mut c = Command::new(name);
        c.current_dir(self.root.join(folder)).env("MAKEFLAGS", self.tokens.flags(self.jobs)).env_remove("CARGO");
        c.env_remove("CARGO_MAKEFLAGS").stdin(Stdio::null());
        if !folder.is_empty() {
            // Each names its build folder itself.
            c.env_remove("RUSTUP_TOOLCHAIN").env_remove("CARGO_TARGET_DIR");
        }
        c
    }
}

/// What the programs of a step print, in a file of its own.
struct Log(fs::File);

impl Log {
    fn new(gate: &Gate, name: &str) -> anyhow::Result<Self> {
        Ok(Self(fs::File::create(gate.log(name)).context("the log")?))
    }

    fn say(&mut self, text: &str) {
        // Without a log the step's end still tells what is wrong.
        let _ = writeln!(self.0, "{text}");
    }

    /// Runs it to its end; says whether it went well.
    fn run(&mut self, c: &mut Command) -> anyhow::Result<bool> {
        let words: Vec<_> = c.get_args().map(|a| a.to_string_lossy()).collect();
        self.say(&format!("== {} {}", c.get_program().to_string_lossy(), words.join(" ")));
        c.stdout(self.0.try_clone()?).stderr(self.0.try_clone()?);
        Ok(c.status().with_context(|| format!("cannot start {}", c.get_program().to_string_lossy()))?.success())
    }
}

/// Permission to work, shared with cargo and the compiler the way `make` does it: a pipe with a byte for each.
struct Tokens(PathBuf);

impl Tokens {
    fn new(dir: &Path, spare: usize) -> anyhow::Result<Self> {
        let path = dir.join(format!("tokens-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        ensure!(Command::new("mkfifo").arg(&path).status().context("mkfifo")?.success(), "mkfifo {}", path.display());
        let tokens = Self(path);
        // As long as one end is open, what was put in stays.
        std::mem::forget(tokens.open(0)?);
        tokens.give(spare)?;
        Ok(tokens)
    }

    fn flags(&self, jobs: usize) -> String {
        format!(" -j{jobs} --jobserver-auth=fifo:{}", self.0.display())
    }

    fn open(&self, flags: i32) -> anyhow::Result<fs::File> {
        fs::OpenOptions::new().read(true).write(true).custom_flags(flags).open(&self.0).context("the tokens")
    }

    /// Takes one, when there is one, and what else is there at once, up to `most`.
    fn take(&self, most: usize) -> anyhow::Result<usize> {
        const NONBLOCK: i32 = 0o4000;
        self.open(0)?.read_exact(&mut [0])?;
        let mut rest = vec![0; most - 1];
        Ok(1 + if rest.is_empty() { 0 } else { self.open(NONBLOCK)?.read(&mut rest).unwrap_or(0) })
    }

    fn give(&self, n: usize) -> anyhow::Result<()> {
        Ok(self.open(0)?.write_all(&vec![b'+'; n])?)
    }
}

impl Drop for Tokens {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Bytes in a folder; what cannot be read counts as nothing.
fn size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

#[test]
fn tests_are_built_first() {
    let names = |only: &[&str]| steps(only).iter().map(|s| s.name).collect::<Vec<_>>();
    assert_eq!(names(&["tests"]), ["build", "tests"]);
    assert_eq!(names(&["format"]), ["format"]);
    assert_eq!(names(&[]).len(), STEPS.len());
}

#[test]
fn arguments() {
    assert_eq!(jobs(&["a", "--jobs", "3", "b"]).unwrap(), (Some(3), vec!["a".into(), "b".into()]));
    assert_eq!(jobs(&[]).unwrap(), (None, vec![]));
    assert!(jobs(&["--jobs"]).is_err() && jobs(&["--jobs", "0"]).is_err());
}
