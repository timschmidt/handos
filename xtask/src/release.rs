//! `cargo xtask release`: the files of a release, from a clean commit, and the entry that makes the website offer
//! them. It publishes nothing. docs/WORKING.md has the steps around it.
//!
//! `site/release.json` says which releases the website offers: the key, and for each the tag on GitHub with the size
//! and SHA-256 of every file. The workflow downloads those, and [`Offered::read`] stops it if one file is another. So
//! what devices get changes with a commit of the owner, and not with what somebody uploads somewhere.
//!
//! After `cargo xtask release` of Orpheus, a project of the same owner.
use crate::gate::outside::{Xtensa, find};
use crate::gate::sizes::{Room, of_a_release};
use crate::gate::{root, target};
use crate::sign::{self, hex};
use anyhow::{Context, bail, ensure};
use hand_update::{KEY_LEN, NOTES_MAX, PublicKey, Secret};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const USAGE: &str = "cargo xtask release --key FILE --build N [--early] [--next-key PUBLIC] | \
    release --draft [--build N] | release --tags";
const PLACE: &str = "site/release.json";
const PAGE: &str = "https://timschmidt.github.io/handos/";

/// A release that the website offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    tag: String,
    version: String,
    build: u32,
    /// Of the update and of its poster: size and SHA-256.
    files: [(u64, String); 2],
}

/// What `site/release.json` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offered {
    /// One public key, or two with a comma while one replaces the other.
    pub key: String,
    pub stable: Entry,
    pub early: Option<Entry>,
}

fn names(build: u32) -> [String; 2] {
    ["hup", "hpo"].map(|e| format!("handos-{build}.{e}"))
}

fn sum(data: &[u8]) -> (u64, String) {
    (data.len() as u64, hex(&Sha256::digest(data)))
}

/// A tag and a version go into commands of the workflow.
fn is_plain(s: &str) -> bool {
    s.len() < 48
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b))
}

impl Entry {
    fn parse(v: &Value) -> anyhow::Result<Self> {
        let word =
            |k: &str| v[k].as_str().filter(|s| is_plain(s)).with_context(|| format!("`{k}` is missing or wrong"));
        let (tag, version) = (word("tag")?, word("version")?);
        ensure!(tag.strip_prefix('v') == Some(version), "{tag} is not the tag of version {version}");
        let build = v["build"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
        let build = build.context("`build` is missing or wrong")?;
        let all = v["files"].as_object().context("`files` is missing")?;
        ensure!(all.len() == 2, "{tag}: two files belong to a release");
        let file = |name: &String| {
            let f = all.get(name).with_context(|| format!("{tag}: {name} is missing"))?;
            let hash = f["sha256"].as_str().filter(|h| h.len() == 64).with_context(|| format!("{name}: `sha256`"))?;
            Ok::<_, anyhow::Error>((f["bytes"].as_u64().with_context(|| format!("{name}: `bytes`"))?, hash.to_owned()))
        };
        let [hup, hpo] = names(build);
        Ok(Self { tag: tag.into(), version: version.into(), build, files: [file(&hup)?, file(&hpo)?] })
    }

    fn json(&self) -> Value {
        let files = names(self.build).into_iter().zip(&self.files);
        let files: serde_json::Map<_, _> =
            files.map(|(n, (bytes, hash))| (n, json!({ "bytes": bytes, "sha256": hash }))).collect();
        json!({ "tag": self.tag, "version": self.version, "build": self.build, "files": files })
    }

    /// The update file in `dir`, once it and its poster are the very ones that are named here.
    fn file(&self, dir: &Path) -> anyhow::Result<PathBuf> {
        for (name, known) in names(self.build).iter().zip(&self.files) {
            let data = fs::read(dir.join(name)).with_context(|| format!("cannot read {name} of {}", self.tag))?;
            ensure!(sum(&data) == *known, "{name} of {} is not the file that {PLACE} names", self.tag);
        }
        Ok(dir.join(&names(self.build)[0]))
    }
}

impl Offered {
    /// None: there is no release yet.
    pub fn parse(text: &str) -> anyhow::Result<Option<Self>> {
        let v: Value = serde_json::from_str(text)?;
        let v = v.as_object().context("not an object")?;
        if v.is_empty() {
            return Ok(None);
        }
        ensure!(v.keys().all(|k| matches!(&**k, "key" | "stable" | "early")), "an unknown entry");
        let key = v.get("key").and_then(Value::as_str).context("`key` is missing")?;
        keys(key)?;
        // Who does not want early versions needs one, too, and so does the page Install.
        let stable = Entry::parse(v.get("stable").context("`stable` is missing")?)?;
        let early = v.get("early").map(Entry::parse).transpose()?;
        ensure!(early.as_ref().is_none_or(|e| e.build > stable.build), "the early version is older than the other");
        Ok(Some(Self { key: key.into(), stable, early }))
    }

    pub fn load() -> anyhow::Result<Option<Self>> {
        let text = fs::read_to_string(root().join(PLACE)).with_context(|| format!("cannot read {PLACE}"))?;
        Self::parse(&text).context(PLACE)
    }

    fn text(&self) -> String {
        let mut v = json!({ "key": self.key, "stable": self.stable.json() });
        if let Some(e) = &self.early {
            v["early"] = e.json();
        }
        format!("{v:#}\n")
    }

    fn all(&self) -> impl Iterator<Item = &Entry> {
        std::iter::once(&self.stable).chain(&self.early)
    }

    /// The update files, in folders with the names of their tags below `dir`: the stable one, and the early one.
    pub fn read(&self, dir: &Path) -> anyhow::Result<(PathBuf, Option<PathBuf>)> {
        let file = |e: &Entry| e.file(&dir.join(&e.tag));
        Ok((file(&self.stable)?, self.early.as_ref().map(file).transpose()?))
    }

    /// With a new release, which has to be one that devices would take.
    fn with(old: Option<&Self>, new: Entry, key: &str, is_early: bool) -> anyhow::Result<Self> {
        let Some(old) = old else {
            ensure!(!is_early, "the first release cannot be an early one: the page Install needs one for everybody");
            return Ok(Self { key: key.into(), stable: new, early: None });
        };
        // The number between is that of the trial, see `run`.
        let last = old.all().map(|e| e.build).max().unwrap_or(0);
        ensure!(new.build >= last + 2, "--build: at least {}, after the {last} that is out", last + 2);
        let signer = key.split(',').next().unwrap_or(key);
        ensure!(
            old.key.split(',').any(|k| k == signer),
            "devices know another key: none would take this. The release before has to bring the new one (--next-key)"
        );
        let key = key.into();
        Ok(match is_early {
            true => Self { key, stable: old.stable.clone(), early: Some(new) },
            // Whoever wants early versions gets this newer one.
            false => Self { key, stable: new, early: None },
        })
    }
}

/// The keys as `HANDOS_KEY` has them.
pub fn keys(text: &str) -> anyhow::Result<Vec<PublicKey>> {
    let all: Option<Vec<_>> = text.split(',').map(|k| sign::unhex::<KEY_LEN>(k.as_bytes())).collect();
    all.context("not a public key of `cargo xtask sign public-key`")
}

/// The section of CHANGELOG.md about this version, without its heading.
fn section<'a>(log: &'a str, version: &str) -> Option<&'a str> {
    let head = format!("\n## [{version}]");
    let body = &log[log.find(&head)? + head.len()..];
    let body = &body[body.find('\n')?..];
    Some(body[..body.find("\n## ").unwrap_or(body.len())].trim())
}

/// Its first paragraph, in one line: what the owner of a device reads before loading the update.
fn notes(section: &str) -> anyhow::Result<String> {
    let first = section.split("\n\n").next().unwrap_or_default();
    let text = first.split_whitespace().collect::<Vec<_>>().join(" ");
    ensure!(!text.is_empty() && !text.starts_with(['#', '-', '*']), "its section has to begin with a plain paragraph");
    ensure!(!text.contains(['`', '[', '*', '_']), "its first paragraph is shown as it is: no marks of Markdown");
    ensure!(text.len() <= NOTES_MAX, "its first paragraph has {} bytes, and {NOTES_MAX} are allowed", text.len());
    Ok(text)
}

/// What the page of the release on GitHub says.
fn page(tag: &str, commit: &str, section: &str) -> String {
    let section = section.replace("](docs/", &format!("](https://github.com/timschmidt/handos/blob/{tag}/docs/"));
    format!(
        "{section}\n\n## Install\n\nA device with HandOS finds it by itself, in Settings, Updates. Or copy the `.hup` \
         file into the folder `Updates` of its card. For a first installation: <{PAGE}install/index.html>.\n\n\
         ## Check\n\n`sha256sum -c SHA256SUMS` tells whether a download is whole. Who made it, two signatures tell, \
         which every device checks. Built from commit `{commit}`.\n"
    )
}

/// The one version of everything that is built.
fn version() -> anyhow::Result<String> {
    let of = |file: &str| -> anyhow::Result<String> {
        let text = fs::read_to_string(root().join(file))?;
        let line = text.lines().find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"'));
        Ok(line.with_context(|| format!("{file} has no version"))?.into())
    };
    let [all, fw, rune] = ["Cargo.toml", "fw/Cargo.toml", "fw-rune/Cargo.toml"].map(of);
    let (all, fw, rune) = (all?, fw?, rune?);
    ensure!(all == fw && fw == rune, "the versions differ: {all}, fw {fw}, fw-rune {rune}");
    ensure!(is_plain(&fw), "version {fw}: letters, digits, dots and hyphens only");
    Ok(fw)
}

fn git(args: &[&str]) -> anyhow::Result<Option<String>> {
    let out = Command::new("git").args(args).current_dir(root()).output().context("cannot start git")?;
    Ok(out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned()))
}

fn done(c: &mut Command, what: &str) -> anyhow::Result<()> {
    ensure!(c.stdin(Stdio::null()).status().with_context(|| format!("cannot start: {what}"))?.success(), "{what}");
    Ok(())
}

/// Builds the firmware, or the Rune image, and looks at it as the gate does.
struct Builder<'a> {
    esp: Xtensa,
    espflash: PathBuf,
    /// Apart from `fw/target`, where somebody may be at work.
    target: PathBuf,
    key: &'a str,
}

impl Builder<'_> {
    fn build(&self, folder: &str, program: &str, build: u32) -> anyhow::Result<PathBuf> {
        let mut c = Command::new("cargo");
        c.current_dir(root().join(folder)).args(["build", "--locked", "--release", "--target-dir"]).arg(&self.target);
        if folder == "fw" {
            c.args(["--features", "release"]).env("HANDOS_KEY", self.key).env("HANDOS_BUILD", build.to_string());
        }
        // Each folder names its own compiler. And a release looks for updates where all others do.
        for name in ["CARGO", "RUSTUP_TOOLCHAIN", "HANDOS_CHECK_ONLY", "HANDOS_UPDATES", "RUSTFLAGS"] {
            c.env_remove(name);
        }
        done(self.esp.set(&mut c), &format!("building {folder} failed"))?;
        Ok(self.target.join("xtensa-esp32s3-none-elf/release").join(program))
    }

    fn look(&self, elf: &Path, tools: &[(&str, Option<&str>)]) -> anyhow::Result<()> {
        for (tool, more) in tools {
            let mut c = Command::new("python3");
            c.current_dir(root()).arg("-B").arg(Path::new("tools").join(tool));
            if !matches!(*tool, "check_paths.py" | "check_cell.py") {
                c.arg(self.esp.objdump());
            }
            done(c.arg(elf).args(more), &format!("{tool} does not let it pass"))?;
        }
        Ok(())
    }

    /// The ELF file and the image of a firmware with this number.
    fn firmware(&self, build: u32, dir: &Path) -> anyhow::Result<[PathBuf; 2]> {
        let elf = self.build("fw", "handos", build)?;
        let tools = ["stack", "psram", "size", "radio", "cell", "paths"].map(|t| format!("check_{t}.py"));
        self.look(&elf, &tools.each_ref().map(|t| (t.as_str(), None)))?;
        let out = [dir.join(format!("handos-{build}.elf")), dir.join(format!("handos-{build}.bin"))];
        fs::copy(&elf, &out[0])?;
        let mut c = Command::new(&self.espflash);
        c.args("save-image --skip-update-check --chip esp32s3 -s 16mb -m dio -f 80mhz".split(' '));
        done(c.arg(&elf).arg(&out[1]), "espflash made no image")?;
        let image = fs::read(&out[1])?;
        for mark in [hand_install::rules::GUARD, hand_install::rules::TRIAL] {
            ensure!(image.windows(mark.len()).any(|w| w == mark), "the image lacks \"{}\"", mark.escape_ascii());
        }
        if let Some(why) = of_a_release(image.len() as u64, Room::read(&root().join("fw/partitions.csv"))?.slot) {
            bail!("the firmware {why}");
        }
        Ok(out)
    }

    fn rune(&self, dir: &Path) -> anyhow::Result<PathBuf> {
        let elf = self.build("fw-rune", "handos-rune", 0)?;
        self.look(
            &elf,
            &[("check_stack.py", Some("aligned")), ("check_atomics.py", Some("none")), ("check_paths.py", None)],
        )?;
        let out = dir.join("rune.bin");
        let mut c = Command::new("python3");
        c.current_dir(root()).args(["-B", "tools/rune_image.py"]).arg(self.esp.objcopy()).arg(&elf).arg(&out);
        c.arg(crate::words::tables(&dir.join("words"))?);
        done(&mut c, "tools/rune_image.py made no image")?;
        Ok(out)
    }
}

#[derive(Default)]
struct Wish<'a> {
    key: Option<&'a str>,
    next: Option<&'a str>,
    build: Option<u32>,
    is_early: bool,
    is_draft: bool,
}

fn wish<'a>(args: &[&'a str]) -> anyhow::Result<Wish<'a>> {
    let (mut w, mut args) = (Wish::default(), args.iter());
    while let Some(name) = args.next() {
        let mut value = || args.next().copied().with_context(|| format!("{name} needs a value"));
        match *name {
            "--key" => w.key = Some(value()?),
            "--next-key" => w.next = Some(value()?),
            "--build" => {
                w.build = Some(value()?.parse().ok().filter(|n| (1..u32::MAX).contains(n)).context("--build")?)
            }
            "--early" => w.is_early = true,
            "--draft" => w.is_draft = true,
            _ => bail!("unknown option {name}\n{USAGE}"),
        }
    }
    ensure!(w.is_draft != w.key.is_some(), "a release needs --key, and a draft takes none\n{USAGE}");
    ensure!(!w.is_draft || !w.is_early && w.next.is_none(), "{USAGE}");
    Ok(w)
}

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    if args == ["--tags"] {
        // For the workflow, which keeps lines like this one.
        let tags: Vec<_> = Offered::load()?.iter().flat_map(Offered::all).map(|e| e.tag.clone()).collect();
        println!("tags={}", tags.join(" "));
        return Ok(());
    }
    let w = wish(args)?;
    let build = w.build.or(w.is_draft.then_some(1)).context("--build N is missing")?;
    let secret = match w.key {
        Some(file) => sign::read_key(Path::new(file))?,
        None => {
            // For this one draft, and for no device.
            let mut seed = [0; Secret::SEED];
            getrandom::fill(&mut seed).map_err(|e| anyhow::anyhow!("no random numbers from the system: {e}"))?;
            Secret::from_seed(&seed)
        }
    };
    let own = hex(&secret.public());
    let key = w.next.map_or(own.clone(), |next| format!("{own},{next}"));
    ensure!(keys(&key)?.len() == 1 + usize::from(w.next.is_some()), "--next-key: one key");

    let (version, commit) = (version()?, git(&["rev-parse", "--short=12", "HEAD"])?.context("no commit")?);
    let tag = format!("v{version}");
    let log = fs::read_to_string(root().join("CHANGELOG.md"))?;
    let (about, text) = if w.is_draft {
        let about = section(&log, &version).or_else(|| section(&log, "Unreleased")).unwrap_or_default();
        (about, format!("Draft of {version} from commit {commit}. Not for a device."))
    } else {
        ensure!(git(&["status", "--porcelain"])?.is_some_and(|s| s.is_empty()), "commit everything first");
        let at = git(&["rev-parse", "--verify", "--quiet", &format!("{tag}^{{commit}}")])?;
        ensure!(at.is_none(), "the tag {tag} exists already: count the version up");
        let about = section(&log, &version).with_context(|| format!("CHANGELOG.md has no section [{version}]"))?;
        (about, notes(about).with_context(|| format!("CHANGELOG.md, [{version}]"))?)
    };
    let offered = if w.is_draft { None } else { Offered::load()? };
    // All that can be wrong, before the long work.
    let none = Entry { tag: tag.clone(), version: version.clone(), build, files: Default::default() };
    Offered::with(offered.as_ref(), none.clone(), &key, w.is_early)?;
    let builder = Builder {
        esp: Xtensa::find().map_err(|why| anyhow::anyhow!(why))?,
        espflash: find("espflash").context("no espflash")?,
        target: target().join("release-build"),
        key: &key,
    };

    let dir = target().join(if w.is_draft { "drafts" } else { "releases" }).join(&tag);
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    let (keep, trial) = (dir.join("keep"), dir.join("trial"));
    for d in [&keep, &trial] {
        fs::create_dir_all(d)?;
    }
    let rune = builder.rune(&keep)?;
    let [hup, hpo] = names(build);
    let update = |build: u32, to: &Path| -> anyhow::Result<PathBuf> {
        let image = &builder.firmware(build, &keep)?[1];
        let out = to.join(&names(build)[0]);
        let (firmware, rune) = (sign::read_firmware(image, build)?, sign::read_rune(&rune)?);
        sign::sign(&out, &secret, build, &version, Some(firmware), Some(rune))?;
        fs::remove_file(image)?;
        Ok(out)
    };
    // The trial first, so that what is left in the build folder is the release.
    update(build + 1, &trial)?;
    let file = update(build, &dir)?;
    sign::poster(&file, &secret, &text)?;
    let files = [fs::read(&file)?, fs::read(dir.join(&hpo))?];
    let entry = Entry { files: files.each_ref().map(|f| sum(f)), ..none };
    let sums: String = [&hup, &hpo].iter().zip(&entry.files).map(|(n, f)| format!("{}  {n}\n", f.1)).collect();
    fs::write(dir.join("SHA256SUMS"), sums)?;
    fs::write(dir.join("NOTES.md"), page(&tag, &commit, about))?;
    let offer = Offered::with(offered.as_ref(), entry.clone(), &key, w.is_early)?;
    fs::write(dir.join("release.json"), offer.text())?;
    // As the workflow of the website will do it.
    ensure!(Offered::parse(&offer.text())?.as_ref() == Some(&offer), "release.json cannot be read again");
    entry.file(&dir)?;
    crate::install_page::check(&file, &keys(&key)?)?;

    let what = if w.is_draft { "A DRAFT, signed with a key that is thrown away" } else { "Nothing is published" };
    println!("\n{}: {version}, build {build}. {what}.", dir.display());
    println!(
        "docs/WORKING.md has the next steps. Copy the folder keep to where it stays: only it tells of a crash where it was."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [&str; 2] = ["ab", "cd"];

    fn key(i: usize) -> String {
        KEY[i].repeat(KEY_LEN)
    }

    fn entry(version: &str, build: u32) -> Entry {
        let files = [b"update", b"poster"].map(|f| sum(&[&f[..], &build.to_le_bytes()].concat()));
        Entry { tag: format!("v{version}"), version: version.into(), build, files }
    }

    fn offered() -> Offered {
        Offered { key: key(0), stable: entry("0.2.0", 4), early: Some(entry("0.3.0-rc.1", 6)) }
    }

    #[test]
    fn what_the_website_offers_is_read_strictly() {
        // The one of the repository, whatever it says today.
        Offered::load().unwrap();
        assert_eq!(Offered::parse("{}").unwrap(), None);
        let all = offered();
        let text = all.text();
        assert_eq!(Offered::parse(&text).unwrap(), Some(all));
        for (good, bad) in [
            ("v0.2.0", "v0.2.0; id"),
            ("v0.2.0", "--repo"),
            ("v0.2.0", "v0.2.1"),
            ("\"0.2.0\"", "\"$(id)\""),
            ("handos-4.hup", "../x.hup"),
            ("handos-4.hpo", "handos-5.hpo"),
            ("\"build\": 4", "\"build\": 0"),
            ("\"build\": 4", "\"build\": 9"),
            ("\"stable\"", "\"other\""),
            ("\"bytes\"", "\"size\""),
            (&*key(0), "abab"),
        ] {
            let other = text.replace(good, bad);
            assert!(other != text && Offered::parse(&other).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_the_named_files_count() {
        let dir = std::env::temp_dir().join(format!("handos-release-{}", std::process::id()));
        let all = offered();
        for e in all.all() {
            fs::create_dir_all(dir.join(&e.tag)).unwrap();
            for (name, what) in names(e.build).iter().zip([b"update", b"poster"]) {
                fs::write(dir.join(&e.tag).join(name), [&what[..], &e.build.to_le_bytes()].concat()).unwrap();
            }
        }
        let (stable, early) = all.read(&dir).unwrap();
        assert!(stable.ends_with("v0.2.0/handos-4.hup") && early.unwrap().ends_with("v0.3.0-rc.1/handos-6.hup"));
        for e in all.all() {
            for name in names(e.build) {
                let file = dir.join(&e.tag).join(name);
                let good = fs::read(&file).unwrap();
                let mut bad = good.clone();
                bad[3] ^= 1;
                fs::write(&file, bad).unwrap();
                assert!(all.read(&dir).is_err(), "{}", file.display());
                fs::remove_file(&file).unwrap();
                assert!(all.read(&dir).is_err(), "{}", file.display());
                fs::write(&file, good).unwrap();
            }
        }
        all.read(&dir).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_release_fits_those_that_are_out() {
        let all = offered();
        let with = |old, build, key: &str, is_early| Offered::with(old, entry("0.4.0", build), key, is_early);
        let first = with(None, 2, &key(0), false).unwrap();
        assert!(first.stable.build == 2 && first.early.is_none());
        assert!(with(None, 2, &key(0), true).is_err(), "the page Install would have none");
        // 7 was the trial of 6.
        assert!(with(Some(&all), 7, &key(0), false).is_err());
        let next = with(Some(&all), 8, &key(0), false).unwrap();
        assert!(next.stable.build == 8 && next.early.is_none());
        let early = with(Some(&all), 8, &key(0), true).unwrap();
        assert!(early.stable == all.stable && early.early.unwrap().build == 8);
        // Another key only after a release that brought it.
        assert!(with(Some(&all), 8, &key(1), false).is_err());
        let both = with(Some(&all), 8, &format!("{},{}", key(0), key(1)), false).unwrap();
        assert_eq!(with(Some(&both), 10, &key(1), false).unwrap().key, key(1));
    }

    #[test]
    fn the_words_come_from_the_changelog() {
        let log = "# Changes\n\n## [Unreleased]\n\n- b\n\n## [0.2.0] 2027-01-02\n\nMaps come\ntwice as fast.\n\n- a [log](docs/STATUS.md)\n\n## [0.1.0]\n\nold\n";
        let s = section(log, "0.2.0").unwrap();
        assert!(notes(s).unwrap() == "Maps come twice as fast." && s.ends_with("STATUS.md)"));
        assert!(notes(section(log, "Unreleased").unwrap()).is_err() && section(log, "0.3.0").is_none());
        assert!(notes("With `marks`.").is_err() && notes(&"long ".repeat(90)).is_err() && notes("").is_err());
        assert!(page("v0.2.0", "abc", s).contains("handos/blob/v0.2.0/docs/STATUS.md)"));
        // The one of the repository.
        let log = fs::read_to_string(root().join("CHANGELOG.md")).unwrap();
        notes(section(&log, "Unreleased").unwrap()).unwrap();
        version().unwrap();
    }

    #[test]
    fn wrong_words_are_refused_before_anything_is_built() {
        for bad in [
            &["--build", "4"][..],
            &["--key", "x", "--draft"],
            &["--key"],
            &["--draft", "--early"],
            &["--draft", "--build", "0"],
            &["--draft", "--publish"],
        ] {
            assert!(wish(bad).is_err(), "{bad:?}");
        }
        assert!(wish(&["--draft"]).is_ok() && wish(&["--key", "x", "--build", "4", "--early"]).is_ok());
    }

    /// Only the step that downloads a release has a token, and not for what strangers send. Every action is pinned.
    #[test]
    fn the_workflow_of_the_website_stays_closed() {
        let y = fs::read_to_string(root().join(".github/workflows/pages.yml")).unwrap();
        assert_eq!(y.matches("github.token").count(), 1);
        assert!(!y.contains("secrets.") && !y.contains("pull_request_target") && !y.contains("HANDOS_KEY"));
        let step = y.split("      - ").find(|s| s.contains("github.token")).unwrap();
        assert!(step.contains("github.event_name != 'pull_request'") && !step.contains("cargo"), "{step}");
        for l in y.lines().filter_map(|l| l.trim_start().trim_start_matches("- ").strip_prefix("uses:")) {
            let pin = l.split('@').nth(1).unwrap().split(' ').next().unwrap();
            assert!(pin.len() == 40 && pin.bytes().all(|b| b.is_ascii_hexdigit()), "{l}");
        }
    }
}
