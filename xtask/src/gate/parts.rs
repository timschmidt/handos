//! The steps that mostly start other programs.
use super::outside::{Xtensa, find, toolchain};
use super::sizes::{self, Room};
use super::{End, Gate, Log};
use anyhow::Context;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const RUNE: &str = "crates/hand-rune";
/// The compiler that Rune needs, as `crates/hand-rune/rust-toolchain.toml` has it.
pub const RUNE_NEEDS: &str = "1.100.0";

/// Runs each cargo command in its folder and goes on after a failure, so that one run tells everything.
/// Lets a release be built without the owner's key: for looking at, never for a device (fw/src/update.rs).
const CHECK_ONLY: &str = "HANDOS_CHECK_ONLY";

fn cargo(gate: &Gate, log: &mut Log, esp: Option<&Xtensa>, all: &[(&str, &str)], remark: &str) -> anyhow::Result<End> {
    let mut failed = Vec::new();
    for (folder, args) in all {
        let mut c = gate.program("cargo", folder);
        c.args(args.split(' '));
        if let Some(e) = esp {
            e.set(&mut c);
        }
        if args.contains("release ") {
            c.env(CHECK_ONLY, "1");
        }
        if !log.run(&mut c)? {
            failed.push(format!("{folder}: cargo {args}"));
        }
    }
    Ok(if failed.is_empty() { End::Passed(remark.into()) } else { End::Failed(failed.join("; ")) })
}

pub fn format(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    let mut all = vec![("", "fmt --all --check")];
    let mut not = Vec::new();
    for (folder, needs) in [(RUNE, RUNE_NEEDS), ("fw", Xtensa::NAME), ("fw-rune", Xtensa::NAME)] {
        match toolchain(needs) {
            Some(_) => all.push((folder, "fmt --check")),
            None => not.push(format!("{folder}: no toolchain {needs}")),
        }
    }
    Ok(match cargo(gate, log, None, &all, "")? {
        End::Passed(_) if !not.is_empty() => End::Not(not.join("; ")),
        end => end,
    })
}

pub fn clippy(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    let args = "clippy --keep-going --workspace --all-targets --all-features --locked -- -D warnings";
    cargo(gate, log, None, &[("", args)], "")
}

/// The files in the repository that this command makes from others.
pub fn made(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    let this = std::env::current_exe()?;
    let mut run = |args: &[&str]| log.run(gate.program(&this.to_string_lossy(), "").args(args));
    if !run(&["reference", "--check"])? {
        return Ok(End::Failed("cargo xtask reference --check".into()));
    }
    if !run(&["samples", "--check"])? {
        return Ok(End::Failed("cargo xtask samples --check".into()));
    }
    if !run(&["words", "--check"])? {
        return Ok(End::Failed("cargo xtask words --check".into()));
    }
    // That stops nobody: it is for the next person who translates.
    let remark = match crate::words::check()?.0.len() {
        0 => String::new(),
        n => format!("{n} texts are not translated: cargo xtask words"),
    };
    if let Err(why) = Xtensa::find() {
        return Ok(End::Not(format!("list of licences: {why}")));
    }
    let good = run(&["licences", "--check"])?;
    Ok(if good { End::Passed(remark) } else { End::Failed("cargo xtask licences --check".into()) })
}

pub fn rune(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    if toolchain(RUNE_NEEDS).is_none() {
        return Ok(End::Not(format!("no toolchain {RUNE_NEEDS}")));
    }
    let all = [
        (RUNE, "build --locked --profile rune"),
        (RUNE, "clippy --locked --profile rune --all-targets -- -D warnings"),
    ];
    cargo(gate, log, None, &all, "")
}

pub fn rune_tests(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    if toolchain(RUNE_NEEDS).is_none() {
        return Ok(End::Not(format!("no toolchain {RUNE_NEEDS}")));
    }
    let args = ["test", "--locked", "--profile", "rune", "--no-fail-fast"];
    if !log.run(gate.program("cargo", RUNE).args(args).arg("--no-run"))? {
        return Ok(End::Failed(format!("{RUNE}: the tests do not build")));
    }
    let good = gate.tests(log, gate.program("cargo", RUNE).args(args))?;
    Ok(if good { End::Passed(String::new()) } else { End::Failed(format!("{RUNE}: cargo {}", args.join(" "))) })
}

pub fn fw_clippy(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    let esp = match Xtensa::find() {
        Ok(e) => e,
        Err(why) => return Ok(End::Not(why)),
    };
    let all = [
        ("fw", "clippy --locked -- -D warnings"),
        ("fw", "clippy --locked --features steps -- -D warnings"),
        ("fw", "clippy --locked --features glass -- -D warnings"),
        ("fw", "clippy --locked --features lab -- -D warnings"),
        ("fw", "clippy --locked --features steps,lab -- -D warnings"),
        ("fw", "clippy --locked --features release -- -D warnings"),
        ("fw", "clippy --locked --no-default-features --features tls -- -D warnings"),
        ("fw", "clippy --locked --features doze-trial -- -D warnings"),
        ("fw", "clippy --locked --features cellular -- -D warnings"),
        ("fw", "clippy --locked --features bluetooth -- -D warnings"),
        ("fw", "clippy --locked --features lora-trial -- -D warnings"),
        ("fw-rune", "clippy --locked -- -D warnings"),
    ];
    // One without its key, and not marked, is a mistake that nobody would see before the first update.
    let mut c = gate.program("cargo", "fw");
    c.args(["clippy", "--locked", "--features", "release"]);
    for name in [CHECK_ONLY, "HANDOS_KEY", "HANDOS_BUILD"] {
        c.env_remove(name);
    }
    if log.run(esp.set(&mut c))? {
        return Ok(End::Failed("fw: a release can be built without key and number".into()));
    }
    cargo(
        gate,
        log,
        Some(&esp),
        &all,
        "plain, steps, lab, both, release, one that never sleeps, the trial of sleeping, cellular, Bluetooth, the trial of sending, and the Rune image",
    )
}

/// A profile like `release` but with a folder of its own: what lies in `release` may be on its way to a device, and
/// must not change under the hands of somebody who installs it.
const PROFILE: &str = "--config profile.gate.inherits=\"release\" --profile gate";

/// What is built for a device: a folder, a program, a name, and the features.
const IMAGES: [(&str, &str, &str, &str); 7] = [
    ("fw", "handos", "plain", ""),
    ("fw", "handos", "release", "release"),
    ("fw", "handos", "steps", "steps"),
    ("fw", "handos", "lab", "lab"),
    // Shows also that `check_cell.py` finds a modem where there is one.
    ("fw", "handos", "cellular", "cellular"),
    // The least internal memory for the main stack. A release with it has some 150 KB more of its slot free.
    ("fw", "handos", "bluetooth", "bluetooth"),
    ("fw-rune", "handos-rune", "rune", ""),
];

/// Some of what lies beside Rune, as the firmware has no room for it. One call of a function for the simulator, and
/// it would be there twice.
const PIECES: [&str; 2] = ["crates/hand-ui/assets/read.hfnt", "crates/hand-speech/src/lexicon.bin"];

pub fn fw_images(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    let esp = match Xtensa::find() {
        Ok(e) => e,
        Err(why) => return Ok(End::Not(why)),
    };
    let room = Room::read(&gate.root.join("fw/partitions.csv"))?;
    let espflash = find("espflash");
    let folder = gate.root.join("fw/target/xtensa-esp32s3-none-elf/gate");
    let (mut failed, mut sizes) = (Vec::new(), Vec::new());
    for (workspace, program, name, features) in IMAGES {
        let mut c = gate.program("cargo", workspace);
        c.args(["build", "--locked"]).args(PROFILE.split(' '));
        if !features.is_empty() {
            c.args(["--features", features]);
        }
        if name == "release" {
            c.env(CHECK_ONLY, "1");
        }
        if !log.run(esp.set(&mut c))? {
            failed.push(format!("{name}: cargo build"));
            continue;
        }
        // The next build puts its own program into the same place, so this one is looked at now.
        let elf = folder.join(program);
        let checks = match name {
            "rune" => vec![("check_stack.py", Some("aligned")), ("check_atomics.py", Some("none"))],
            // Its measurements run on a large stack of their own, which the script does not know.
            "lab" => vec![("check_stack.py", Some("aligned")), ("check_radio.py", None)],
            _ => vec![
                ("check_stack.py", None),
                ("check_psram.py", None),
                ("check_size.py", None),
                ("check_radio.py", None),
            ],
        };
        // The folders of the PC that built it say who that was.
        let cell = ("check_cell.py", (name == "cellular").then_some("with"));
        let cell = (name != "rune").then_some(cell);
        for (tool, more) in checks.into_iter().chain(cell).chain([("check_paths.py", None)]) {
            let mut c = gate.program("python3", "");
            c.arg("-B").arg(Path::new("tools").join(tool));
            if !matches!(tool, "check_paths.py" | "check_cell.py") {
                c.arg(esp.objdump());
            }
            c.arg(&elf).args(more);
            if !log.run(&mut c)? {
                failed.push(format!("{name}: {tool}"));
            }
        }
        let image = gate.dir.join(format!("{name}.bin"));
        let _ = fs::remove_file(&image);
        let (mut c, most) = if name == "rune" {
            let mut c = gate.program("python3", "");
            c.args(["-B", "tools/rune_image.py"]).arg(esp.objcopy());
            (c, room.rune)
        } else if let Some(espflash) = &espflash {
            // As tools/install.py makes it. Only a file is written: this needs no device and looks for none.
            let mut c = Command::new(espflash);
            c.args("save-image --skip-update-check --chip esp32s3 -s 16mb -m dio -f 80mhz".split(' '));
            (c, room.slot)
        } else {
            continue;
        };
        c.arg(&elf).arg(&image);
        if name == "rune" {
            c.arg(crate::words::tables(&gate.dir.join("words"))?);
        }
        if !log.run(&mut c)? {
            failed.push(format!("{name}: no image"));
            continue;
        }
        let bytes = fs::read(&image)?;
        for mark in [hand_install::rules::GUARD, hand_install::rules::TRIAL] {
            // Without them both installers refuse the image.
            if name != "rune" && !bytes.windows(mark.len()).any(|w| w == mark) {
                failed.push(format!("{name}: the image lacks \"{}\"", mark.escape_ascii()));
            }
        }
        if name != "rune" {
            for file in PIECES {
                let piece = fs::read(gate.root.join(file))?;
                // Some bytes from its middle: two of them may begin alike.
                let some = &piece[piece.len() / 2..][..64];
                if bytes.windows(some.len()).any(|w| w == some) {
                    failed.push(format!("{name}: {file} is in the firmware, not only beside Rune"));
                }
            }
        }
        let size = bytes.len() as u64;
        let (line, fits) = sizes::line(name, size, most);
        fs::remove_file(&image)?;
        log.say(&line);
        // A lab build goes to nobody; it is enough to know.
        if !fits && name != "lab" {
            failed.push(format!("{name} does not fit"));
        } else if let Some(why) = sizes::kept(name).and_then(|kept| sizes::too_large(size, most, kept)) {
            failed.push(format!("{name} {why}"));
        }
        sizes.push(line);
    }
    let sizes = sizes.join("; ");
    Ok(match (failed.is_empty(), espflash) {
        (false, _) => End::Failed(format!("{}. {sizes}", failed.join(", "))),
        (_, None) => End::Not(format!("the firmware's size: no espflash. {sizes}")),
        _ => End::Passed(sizes),
    })
}

/// Builds the website apart from the one that somebody may be looking at, and looks for mistakes in it.
pub fn site(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    let out = gate.dir.join("site");
    let (bad, remark) = crate::site::checked(&out)?;
    fs::remove_dir_all(&out)?;
    bad.iter().for_each(|b| log.say(b));
    Ok(match bad.first() {
        None => End::Passed(remark),
        Some(first) => End::Failed(format!("{} mistakes, the first {first}", bad.len())),
    })
}

/// The tests of the tools, which need no device, and a look at whether the other tools can be read at all.
pub fn python(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    if find("python3").is_none() {
        return Ok(End::Not("no python3".into()));
    }
    let mut failed = Vec::new();
    let files = gate.files()?;
    let read = "import ast, sys\nfor f in sys.argv[1:]: ast.parse(open(f, 'rb').read(), f)";
    let python: Vec<_> = files.iter().filter(|f| f.extension().is_some_and(|e| e == "py")).collect();
    if !log.run(gate.program("python3", "").args(["-B", "-c", read]).args(&python))? {
        failed.push("a file with a mistake".into());
    }
    let tests: Vec<_> = python.iter().filter(|f| f.to_string_lossy().starts_with("tools/test_")).collect();
    for t in &tests {
        if !log.run(gate.program("python3", "").arg("-B").arg(t))? {
            failed.push(t.display().to_string());
        }
    }
    let remark = format!("{} files with tests, {} read", tests.len(), python.len());
    Ok(if failed.is_empty() { End::Passed(remark) } else { End::Failed(failed.join(", ")) })
}

/// Draws the design packet again, in a copy, and compares. Another version of a font or of Pillow gives other pixels,
/// so a PC with others cannot check it.
pub fn design(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    let probe = "import sys, tomllib, PIL.Image\nsys.path.insert(0, 'design/tools')\nimport px";
    if find("python3").is_none() || !log.run(gate.program("python3", "").args(["-B", "-c", probe]))? {
        return Ok(End::Not("needs Python 3.11, Pillow and the fonts, see design/README.md".into()));
    }
    let copy = gate.dir.join("design-copy");
    let _ = fs::remove_dir_all(&copy);
    // The generator quotes the reference and the list of licences, and shows the icons of the samples.
    let (files, more): (Vec<PathBuf>, Vec<PathBuf>) = gate
        .files()?
        .into_iter()
        .filter(|f| ["design", "docs/rune", "crates/hand-about", "apps"].iter().any(|d| f.starts_with(d)))
        .partition(|f| f.starts_with("design"));
    for f in files.iter().chain(&more) {
        let to = copy.join(f);
        fs::create_dir_all(to.parent().context("no folder")?)?;
        fs::copy(gate.root.join(f), &to)?;
    }
    if !log.run(gate.program("python3", "").arg("-B").arg(copy.join("design/tools/build.py")))? {
        return Ok(End::Failed("design/tools/build.py".into()));
    }
    let same = "import sys, PIL.Image as I, PIL.ImageChops as C\na, b = (I.open(f) for f in sys.argv[1:])\n\
                sys.exit(a.size != b.size or C.difference(a.convert('RGBA'), b.convert('RGBA')).getbbox(alpha_only=False) is not None)";
    let mut other = Vec::new();
    for f in &files {
        let (old, new) = (gate.root.join(f), copy.join(f));
        // The same picture may be packed in another way.
        let equal = fs::read(&old)? == fs::read(&new)?
            || f.extension().is_some_and(|e| e == "png")
                && log.run(gate.program("python3", "").args(["-B", "-c", same]).args([&old, &new]))?;
        if !equal {
            log.say(&format!("other than in the repository: {}", f.display()));
            other.push(f.display().to_string());
        }
    }
    let had: BTreeSet<_> = files.iter().cloned().collect();
    let made = walk(&copy.join("design"))?.into_iter().map(|p| p.strip_prefix(&copy).map(Path::to_owned));
    for f in made.collect::<Result<Vec<_>, _>>()?.iter().filter(|f| !had.contains(*f)) {
        log.say(&format!("not in the repository: {}", f.display()));
        other.push(f.display().to_string());
    }
    fs::remove_dir_all(&copy)?;
    Ok(match other.len() {
        0 => End::Passed(format!("{} files as in the repository", files.len())),
        n => End::Failed(format!("{n} files come out differently: {} …", other[0])),
    })
}

fn walk(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut all = Vec::new();
    for e in fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() { all.extend(walk(&p)?) } else { all.push(p) }
    }
    Ok(all)
}
