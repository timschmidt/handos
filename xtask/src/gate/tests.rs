//! The workspace's tests. Cargo builds them and says where they are; they run here, several files at a time, which
//! cargo itself does not do.
use super::outside::find;
use super::{End, Gate, Log, root};
use anyhow::{Context, ensure};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// A program with tests is stopped after so much work, or so much waiting: with much else to do on the PC, ten minutes
/// of work may take an hour.
const LONGEST: Duration = Duration::from_secs(600);
const WAITED: Duration = Duration::from_secs(3600);
/// Threads of one file with tests, at most.
const THREADS: usize = 4;
/// Files at the same time, at most.
const FILES: usize = 6;

const LIST: &str = "tests.json";

/// Tests that are ignored because they need a program: they run if it is there.
const EXTRA: &[(&str, &str, &str)] =
    &[("hand-term", "tmux", "random_output_looks_as_in_tmux"), ("hand-term", "infocmp", "keys_are_those_of_xterm")];

pub fn build(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    build_to(gate, log, LIST, &["--workspace"])
}

/// Builds the tests of what `of` says, and writes down where they are.
pub fn build_to(gate: &Gate, log: &mut Log, list: &str, of: &[&str]) -> anyhow::Result<End> {
    let _ = fs::remove_file(gate.dir.join(list));
    let mut c = gate.program("cargo", "");
    c.arg("test").args(of).args(["--all-features", "--locked", "--no-run", "--message-format"]);
    c.arg("json-render-diagnostics").stderr(log.0.try_clone()?).stdout(Stdio::piped());
    let out = c.spawn().context("cargo")?.wait_with_output()?;
    if !out.status.success() {
        return Ok(End::Failed("cargo test --no-run".into()));
    }
    let mut all = Vec::new();
    for l in String::from_utf8(out.stdout)?.lines() {
        let m: Value = serde_json::from_str(l)?;
        let Some(program) = m["executable"].as_str().filter(|_| m["profile"]["test"] == true) else { continue };
        let folder = PathBuf::from(m["manifest_path"].as_str().context("no path")?).with_file_name("");
        let package = folder.file_name().context("no folder")?.to_string_lossy().into_owned();
        let kind = m["target"]["kind"][0].as_str().context("no kind")?;
        let name =
            format!("{package} {}", if kind == "test" { m["target"]["name"].as_str().unwrap_or("?") } else { kind });
        all.push(serde_json::json!([name, program, folder.to_string_lossy()]));
    }
    ensure!(!all.is_empty(), "cargo built no tests");
    fs::write(gate.dir.join(list), serde_json::to_vec(&all)?)?;
    Ok(End::Passed(format!("{} files with tests", all.len())))
}

pub fn docs(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    let mut c = gate.program("cargo", "");
    // `--doc` asks a copied library too, though its Cargo.toml says no: its examples want what is not built here.
    let copied = ["--exclude", "sntrup761"];
    let good = gate.tests(log, c.args(["test", "--doc", "--workspace", "--all-features", "--locked"]).args(copied))?;
    if !good {
        return Ok(End::Failed("cargo test --doc".into()));
    }
    // What the firmware leaves out is there with all features, so this has to be looked at without them.
    let less = ["test", "-p", "uc8253", "--no-default-features", "--test", "one_rate", "--locked"];
    let good = gate.tests(log, gate.program("cargo", "").args(less))?;
    Ok(if good { End::Passed(String::new()) } else { End::Failed(format!("cargo {}", less.join(" "))) })
}

/// One file with tests, or some of its tests.
struct File {
    name: String,
    program: PathBuf,
    folder: PathBuf,
    /// Only these tests, by their whole names.
    only: Vec<String>,
    /// They are among the ignored ones.
    ignored: bool,
}

#[derive(Default)]
struct Sum {
    passed: u32,
    ignored: u32,
    failed: Vec<String>,
    /// What failed at first but not when repeated alone.
    shaky: Vec<String>,
    not: Vec<String>,
    took: Vec<(Duration, String)>,
}

pub fn run(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    run_from(gate, log, LIST, true, &[])
}

/// Runs the tests that [`build_to`] has built, but for the files `without`. What needs other programs is tried only if
/// `outside` says so.
pub fn run_from(gate: &Gate, log: &mut Log, list: &str, outside: bool, without: &[&str]) -> anyhow::Result<End> {
    let Ok(list) = fs::read(gate.dir.join(list)) else {
        return Ok(End::Not("the step `build` has not built the tests".into()));
    };
    let mut list: Vec<[String; 3]> = serde_json::from_slice(&list)?;
    for name in without {
        let before = list.len();
        list.retain(|l| l[0] != *name);
        ensure!(list.len() < before, "there is no file with tests {name}");
    }
    let mut files: Vec<File> = Vec::new();
    let mut sum = Sum::default();
    for [name, program, folder] in list {
        for (package, needs, test) in EXTRA.iter().filter(|_| outside) {
            let file = if *needs == "tmux" { "tmux" } else { "terminfo" };
            if name == format!("{package} {file}") {
                match find(needs) {
                    Some(_) => files.push(File {
                        name: format!("{name} with {needs}"),
                        program: (&program).into(),
                        folder: (&folder).into(),
                        only: vec![test.to_string()],
                        ignored: true,
                    }),
                    None => sum.not.push(format!("{name}: no {needs}")),
                }
            }
        }
        files.push(File { name, program: program.into(), folder: folder.into(), only: Vec::new(), ignored: false });
    }
    // Servers of the tests keep their files here.
    let ssh = gate.dir.join("ssh");
    fs::create_dir_all(&ssh)?;
    let ssh = match ["sshd", "ssh-keygen"].iter().find(|p| find(p).is_none()) {
        _ if !outside => None,
        Some(p) => {
            sum.not.push(format!("SSH against a real server: no {p}"));
            None
        }
        None => Some(ssh),
    };
    let (next, sum) = (Mutex::new(files.into_iter()), Mutex::new((sum, log)));
    let again = Mutex::new(Vec::new());
    // This step works through its test programs alone, so the process that it stands for is theirs.
    gate.tokens.give(1)?;
    std::thread::scope(|scope| {
        let work = || -> anyhow::Result<()> {
            loop {
                let Some(file) = next.lock().expect("no panic").next() else { return Ok(()) };
                let threads = gate.tokens.take(THREADS)?;
                let start = Instant::now();
                let end = one(gate, &file, threads, ssh.as_ref());
                gate.tokens.give(threads)?;
                let (text, good) = end?;
                let mut s = sum.lock().expect("no panic");
                s.0.took.push((start.elapsed(), file.name.clone()));
                s.0.add(&file.name, &text);
                s.1.say(&format!("== {} {}", file.name, if good { "passed" } else { "FAILED" }));
                if !good {
                    s.1.say(&text);
                    let failed = failures(&text);
                    let only = if failed.is_empty() { file.only.clone() } else { failed };
                    again.lock().expect("no panic").push(File { only, ..file });
                }
            }
        };
        let all: Vec<_> = (0..FILES).map(|_| scope.spawn(work)).collect();
        all.into_iter().try_for_each(|t| t.join().expect("no panic"))
    })?;
    gate.tokens.take(1)?;
    let (mut s, log) = sum.into_inner().expect("no panic");
    // Some tests wait for servers and other programs for a few seconds only, which is too little on a PC with much to
    // do. Alone they get another chance, but the list at the end says so.
    for file in again.into_inner().expect("no panic") {
        let (text, good) = one(gate, &file, 1, ssh.as_ref())?;
        let tests = if file.only.is_empty() { "ended early".into() } else { file.only.join(", ") };
        log.say(&format!("== again alone: {} {}", file.name, if good { "passed" } else { "FAILED" }));
        if !good {
            log.say(&text);
        }
        if good { &mut s.shaky } else { &mut s.failed }.push(format!("{} ({tests})", file.name));
    }
    s.took.sort_by(|a, b| b.cmp(a));
    log.say("== the slowest");
    s.took.iter().take(25).for_each(|(t, n)| log.say(&format!("{:7.1} s  {n}", t.as_secs_f32())));
    if !s.failed.is_empty() {
        // Again at the end, which is what gets shown.
        s.failed.iter().for_each(|f| log.say(&format!("FAILED {f}")));
        return Ok(End::Failed(s.failed.join(", ")));
    }
    if !outside {
        s.not.clear();
    }
    s.not.sort();
    s.not.dedup();
    s.not.iter().for_each(|n| log.say(&format!("not checked: {n}")));
    let slow = s.took.first().map_or(String::new(), |(t, n)| format!("; slowest {n}, {:.0} s", t.as_secs_f32()));
    let shaky =
        if s.shaky.is_empty() { String::new() } else { format!("; ONLY WHEN REPEATED: {}", s.shaky.join(", ")) };
    let remark = format!("{} tests, {} more only run by hand{slow}{shaky}", s.passed, s.ignored);
    Ok(if s.not.is_empty() { End::Passed(remark) } else { End::Not(format!("{}; {remark}", s.not.join("; "))) })
}

impl Sum {
    fn add(&mut self, name: &str, text: &str) {
        for l in text.lines() {
            if let Some(counts) = l.strip_prefix("test result: ") {
                let n = |what: &str| {
                    let before = counts.split(what).next().and_then(|c| c.trim().rsplit(' ').next()?.parse().ok());
                    before.unwrap_or(0)
                };
                self.passed += n(" passed");
                self.ignored += n(" ignored");
            }
            // The words of tests that do nothing without something.
            if l.starts_with("skipped: ") || l.ends_with(": skipped") {
                self.not.push(format!("{name}: {}", l.trim_start_matches("skipped: ").trim_end_matches(": skipped")));
            }
        }
    }
}

/// The tests that failed. None: the program ended before it could say.
fn failures(text: &str) -> Vec<String> {
    let of = |l: &str| l.strip_prefix("test ")?.strip_suffix(" ... FAILED").map(str::to_owned);
    text.lines().filter_map(of).collect()
}

#[test]
fn counts_and_failures() {
    let text = "test a::b ... ok\ntest c ... FAILED\nskipped: no server\n\
        test result: FAILED. 12 passed; 1 failed; 3 ignored; 0 measured; 0 filtered out; finished in 0.1s\n";
    let mut s = Sum::default();
    s.add("x", text);
    assert_eq!((s.passed, s.ignored, &s.not[..]), (12, 3, &["x: no server".to_string()][..]));
    assert_eq!(failures(text), ["c"]);
}

/// The processor time of a program that runs, of all its threads.
fn worked(id: u32) -> Duration {
    let all = fs::read_to_string(format!("/proc/{id}/stat")).unwrap_or_default();
    // After the name, which may hold spaces, the 12th and the 13th, in hundredths of a second.
    let after = all.rsplit(')').next().unwrap_or_default();
    let ticks: u64 = after.split_whitespace().skip(11).take(2).filter_map(|n| n.parse::<u64>().ok()).sum();
    Duration::from_millis(ticks * 10)
}

#[test]
fn work_is_counted() {
    let start = Instant::now();
    while worked(std::process::id()) < Duration::from_millis(50) {
        assert!(start.elapsed() < Duration::from_secs(60));
    }
    assert_eq!(worked(u32::MAX), Duration::ZERO);
}

fn one(gate: &Gate, file: &File, threads: usize, ssh: Option<&PathBuf>) -> anyhow::Result<(String, bool)> {
    // Another step may run a test of the same name at the same time, in 32 bits.
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let path = gate.dir.join(format!("test-{n}-{}.log", file.name.replace(' ', "-")));
    let out = fs::File::create(&path)?;
    let mut c = gate.program(&file.program.to_string_lossy(), "");
    // As cargo has it.
    c.current_dir(&file.folder).env("CARGO_MANIFEST_DIR", &file.folder).env_remove("MAKEFLAGS");
    // The step `rune` builds it there, wherever the tests are. Without this an old one could be found.
    c.env("HAND_RUNE", root().join("target/rune/hand-rune"));
    c.args(["--show-output", "--test-threads", &threads.to_string()]);
    if !file.only.is_empty() {
        c.arg("--exact").args(&file.only);
    }
    if file.ignored {
        c.arg("--ignored");
    }
    if let Some(dir) = ssh {
        c.env("HAND_SSH_TEST_DIR", dir);
    }
    let mut child = c.stdout(out.try_clone()?).stderr(out).spawn().with_context(|| file.name.clone())?;
    let start = Instant::now();
    let mut stopped = false;
    let good = loop {
        if let Some(s) = child.try_wait()? {
            break s.success();
        }
        if worked(child.id()) > LONGEST || start.elapsed() > WAITED {
            child.kill()?;
            child.wait()?;
            stopped = true;
            break false;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut text = String::from_utf8_lossy(&fs::read(&path)?).into_owned();
    if stopped {
        text += &format!("\nstopped after {} s\n", start.elapsed().as_secs());
    }
    fs::remove_file(&path)?;
    Ok((text, good))
}
