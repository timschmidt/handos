//! `cargo xtask coverage`: which code no test on the PC has run, with the coverage of the compiler itself
//! (`-C instrument-coverage`) and the `llvm-profdata` and `llvm-cov` that belong to it (the part `llvm-tools` of the
//! toolchain).
//!
//! It counts regions, pieces of code that run or do not run as a whole. Code that is built many times, such as generic
//! functions and crates in many test programs, has run if it did in one of them. The approach is that of `xtask cover`
//! in Orpheus (docs/VENDORED.md), without its branches, which need a nightly compiler.
//!
//! The workspaces of Rune and of the firmware are not in it, nor are other programs that a test starts.
use anyhow::{Context, bail, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Files and functions that are printed; the lists in the folder have all.
const SHOWN: usize = 40;

/// Line and column of the beginning and the end.
type Span = [u64; 4];

#[derive(Default)]
struct File {
    /// Whether it has run.
    regions: BTreeMap<Span, bool>,
    /// Whether it has run.
    functions: BTreeMap<Span, bool>,
}

impl File {
    fn missed(&self) -> usize {
        self.regions.values().filter(|ran| !**ran).count()
    }
    fn percent(&self) -> f64 {
        percent(self.missed(), self.regions.len())
    }
}

fn percent(missed: usize, all: usize) -> f64 {
    if all == 0 { 100.0 } else { 100.0 * (all - missed) as f64 / all as f64 }
}

type Files = BTreeMap<String, File>;

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    let (jobs, crates) = crate::gate::jobs(args)?;
    ensure!(crates.iter().all(|c| !c.starts_with('-')), "only names of crates, and --jobs N");
    crate::gate::stand_back();
    let (host, tools) = tools()?;
    let folder = crate::gate::target().join("coverage");
    let raw = folder.join("raw");
    std::fs::remove_dir_all(&raw).ok();
    std::fs::create_dir_all(&raw)?;

    // As in the gate: without this folder, the tests against a real server pass without having done anything.
    let ssh = folder.join("ssh");
    std::fs::create_dir_all(&ssh)?;

    let cargo = || {
        let mut c = Command::new("cargo");
        // The host is named, so that programs of the build and macros are built without it.
        // Of crates and programs too, where they have any.
        c.args(["test", "--locked", "--all-features", "--tests", "--target", &host]);
        c.args(["--jobs", &jobs.unwrap_or(4).to_string()]);
        match &crates[..] {
            [] => _ = c.arg("--workspace"),
            some => some.iter().for_each(|n| _ = c.args(["--package", n])),
        }
        c.current_dir(crate::gate::root())
            .env("CARGO_TARGET_DIR", &folder)
            .env("RUSTFLAGS", "-C instrument-coverage")
            .env("CARGO_INCREMENTAL", "0")
            .env("HAND_SSH_TEST_DIR", &ssh)
            // Costs only room here.
            .env("CARGO_PROFILE_TEST_DEBUG", "0")
            .env("CARGO_PROFILE_DEV_DEBUG", "0")
            // Of each program a few files, into which its processes add what they ran.
            .env("LLVM_PROFILE_FILE", raw.join("%4m.profraw"));
        c
    };
    println!("building the tests");
    let format = ["--no-run", "--message-format", "json-render-diagnostics"];
    let built = cargo().args(format).stderr(Stdio::inherit()).output()?;
    ensure!(built.status.success(), "the tests do not build");
    let programs = programs(&String::from_utf8_lossy(&built.stdout));
    println!("running {} programs", programs.len());
    let log = folder.join("tests.log");
    let out = std::fs::File::create(&log)?;
    let good = cargo().arg("--no-fail-fast").stderr(out.try_clone()?).stdout(out).status()?.success();

    let all = folder.join("all.profdata");
    let parts: Vec<PathBuf> = std::fs::read_dir(&raw)?.filter_map(|e| Some(e.ok()?.path())).collect();
    ensure!(!parts.is_empty(), "no test has written anything, see {}", log.display());
    let merged =
        Command::new(tools.join("llvm-profdata")).args(["merge", "-sparse", "-o"]).arg(&all).args(&parts).status()?;
    ensure!(merged.success(), "llvm-profdata merge");
    std::fs::remove_dir_all(&raw).ok();

    let mut files = Files::new();
    for p in &programs {
        let out = Command::new(tools.join("llvm-cov"))
            .args(["export", "-format=text", "-skip-expansions"])
            .arg(format!("-instr-profile={}", all.display()))
            .arg(p)
            .output()?;
        let said = String::from_utf8_lossy(&out.stderr);
        // A test for other features is an empty program with these.
        if said.contains("no coverage data found") {
            continue;
        }
        ensure!(out.status.success(), "llvm-cov export {}: {said}", p.display());
        let v = serde_json::from_slice(&out.stdout).with_context(|| format!("the answer for {}", p.display()))?;
        add(&mut files, &v, crate::gate::root(), &crates);
    }
    ensure!(!files.is_empty(), "nothing of this tree was in the tests");
    report(&files, &folder)?;
    if !good {
        println!("Some tests failed, see {}", log.display());
    }
    Ok(())
}

/// The name of this PC's kind, and the folder with the programs.
fn tools() -> anyhow::Result<(String, PathBuf)> {
    let ask = |args: &[&str]| -> anyhow::Result<String> {
        let out = Command::new("rustc").args(args).current_dir(crate::gate::root()).output().context("start rustc")?;
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    };
    let host = ask(&["-vV"])?.lines().find_map(|l| l.strip_prefix("host: ").map(str::to_owned)).context("no host")?;
    let folder = Path::new(&ask(&["--print", "sysroot"])?).join("lib/rustlib").join(&host).join("bin");
    if !folder.join("llvm-cov").exists() {
        bail!("this needs the part llvm-tools of the toolchain: rustup component add llvm-tools");
    }
    Ok((host, folder))
}

/// The test programs that cargo has built.
fn programs(text: &str) -> BTreeSet<PathBuf> {
    let of = |l: &str| Some(serde_json::from_str::<Value>(l).ok()?["executable"].as_str()?.into());
    text.lines().filter_map(of).collect()
}

/// Adds what one program has of the sources below `root`, but for those of the tests.
fn add(files: &mut Files, export: &Value, root: &Path, crates: &[String]) {
    let none = Vec::new();
    let list = |v: &Value| v.as_array().unwrap_or(&none).clone();
    for f in list(&export["data"]).iter().flat_map(|d| list(&d["functions"])) {
        let names = list(&f["filenames"]);
        let mut first = true;
        for r in list(&f["regions"]) {
            let n: Vec<u64> = list(&r).iter().filter_map(Value::as_u64).collect();
            // Where it is, how often it ran, its file, the file that it was put into, and its kind: 0 is code.
            let [a, b, c, d, times, file, _, 0] = n[..] else { continue };
            let Some(path) = names.get(file as usize).and_then(Value::as_str).and_then(|p| ours(p, root)) else {
                continue;
            };
            if !crates.is_empty() && !crates.iter().any(|k| path.starts_with(&format!("crates/{k}/"))) {
                continue;
            }
            let to = files.entry(path).or_default();
            *to.regions.entry([a, b, c, d]).or_default() |= times > 0;
            if std::mem::take(&mut first) {
                *to.functions.entry([a, b, c, d]).or_default() |= times > 0;
            }
        }
    }
}

/// The path in this tree, if it is not the code of a test.
fn ours(path: &str, root: &Path) -> Option<String> {
    let path = Path::new(path).strip_prefix(root).ok()?.to_str()?;
    let of_tests =
        |p: &str| matches!(p, "tests" | "fuzz" | "benches" | "examples" | "target" | "tests.rs" | "testing.rs");
    (!path.split('/').any(of_tests)).then(|| path.to_owned())
}

fn report(files: &Files, folder: &Path) -> anyhow::Result<()> {
    let mut crates: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let (mut lines, mut never) = (Vec::new(), Vec::new());
    for (path, f) in files {
        let name = path.split('/').take(2).collect::<Vec<_>>().join("/");
        let c = crates.entry(name).or_default();
        *c = (c.0 + f.missed(), c.1 + f.regions.len());
        lines.push((f.missed(), format!("{:5.1} % {:6} missed  {path}", f.percent(), f.missed())));
        let source = std::fs::read_to_string(crate::gate::root().join(path))?;
        for (at, ran) in &f.functions {
            if !ran {
                let line = source.lines().nth(at[0].saturating_sub(1) as usize).unwrap_or("").trim();
                let inside = f.regions.keys().filter(|r| r[..2] >= at[..2] && r[2..] <= at[2..]).count();
                never.push((inside, format!("{inside:4}  {path}:{}  {line}", at[0])));
            }
        }
    }
    lines.sort_by(|a, b| b.cmp(a));
    never.sort_by(|a, b| b.cmp(a));
    let text = |all: &[(usize, String)]| all.iter().fold(String::new(), |t, l| t + &l.1 + "\n");
    std::fs::write(folder.join("files.txt"), text(&lines))?;
    std::fs::write(folder.join("functions.txt"), text(&never))?;

    let mut out = String::from("Crates\n");
    let mut sorted: Vec<_> = crates.iter().map(|(n, (missed, all))| (percent(*missed, *all), n, missed)).collect();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    sorted.iter().for_each(|(p, n, missed)| _ = writeln!(out, "{p:5.1} % {missed:6} missed  {n}"));
    let (missed, all) = crates.values().fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    _ = writeln!(out, "{:5.1} % {missed:6} missed  of {all} regions\n\nFiles that miss most", percent(missed, all));
    out += &text(&lines[..lines.len().min(SHOWN)]);
    _ = writeln!(out, "\nLargest functions that never ran");
    out += &text(&never[..never.len().min(SHOWN)]);
    println!("{out}\nAll: files.txt and functions.txt in {}", folder.display());
    Ok(())
}

#[test]
fn what_several_programs_ran() {
    let root = Path::new("/r");
    let export = |times: u64| {
        serde_json::json!({ "data": [{ "functions": [{
            "filenames": ["/r/crates/hand-pim/src/a.rs", "/r/crates/hand-pim/tests/b.rs", "/other/c.rs"],
            "regions": [
                [1, 1, 9, 2, times, 0, 0, 0],
                [3, 5, 4, 6, 0, 0, 0, 0],
                [3, 5, 4, 6, 0, 0, 0, 2],
                [1, 1, 2, 2, 0, 1, 0, 0],
                [1, 1, 2, 2, 0, 2, 0, 0],
            ],
        }] }] })
    };
    let mut files = Files::new();
    add(&mut files, &export(0), root, &[]);
    assert_eq!(files["crates/hand-pim/src/a.rs"].missed(), 2);
    add(&mut files, &export(3), root, &[]);
    assert_eq!(files.len(), 1);
    let f = &files["crates/hand-pim/src/a.rs"];
    assert_eq!((f.missed(), f.regions.len()), (1, 2));
    assert!(f.functions[&[1, 1, 9, 2]]);
    add(&mut files, &export(3), root, &["hand-fs".into()]);
    assert_eq!(files.len(), 1);
}
