//! `cargo xtask install-page`: the program of the page Install, from `crates/hand-install`, into
//! `target/site/install/pkg`, and a release beside it, with what devices read to find it (`sign poster`). With `--test` the page is tried in a real browser without a
//! window, against a simulated chip.
use crate::gate::{root, target};
use crate::release::{Offered, keys};
use crate::sign::check_poster;
use anyhow::{Context, bail, ensure};
use hand_install::rules::{self, FIRST_RECORD};
use hand_install::{map, session, signed, sim};
use hand_update::{BOARD_T_DECK_PRO, Header, KEY_LEN, Part, PublicKey, Secret, Stamp};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const NAME: &str = "hand_install.wasm";
/// The page waits for it before it can do anything.
const MOST: u64 = 400_000;

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    let mut key = std::env::var("HANDOS_KEY").ok().filter(|k| !k.is_empty());
    let (release, early) = match args {
        [] => (None, None),
        ["--release", file] => (Some(PathBuf::from(file)), None),
        ["--release", file, "--early", early] => (Some(PathBuf::from(file)), Some(PathBuf::from(early))),
        ["--published", dir] => match Offered::load()? {
            Some(o) => {
                let (release, early) = o.read(Path::new(dir))?;
                key = Some(o.key);
                (Some(release), early)
            }
            None => (None, None),
        },
        ["--test"] => return test(),
        _ => bail!("cargo xtask install-page [--release FILE.hup [--early FILE.hup] | --published DIR | --test]"),
    };
    let known = key.as_deref().map(keys).transpose().context("HANDOS_KEY")?.unwrap_or_default();
    let out = target().join("site/install");
    // First: nothing is replaced by a release that is none.
    let release = release.map(|p| check(&p, &known)).transpose()?;
    let early = early.map(|p| check(&p, &known)).transpose()?;
    let to = out.join("pkg").join(NAME);
    let len = build(&to, key.as_deref(), false)?;
    println!("{} KB in {}", len.div_ceil(1000), to.display());
    let place = out.join("release");
    if place.exists() {
        fs::remove_dir_all(&place)?;
    }
    match release {
        None => println!("without a release: the page says that there is none"),
        Some(r) => offer(&place, &r, early.as_ref())?,
    }
    Ok(())
}

/// A release, what is in it, and its poster.
pub type Posted = (Vec<u8>, signed::Release, Vec<u8>);

/// What the page and the devices find. Whoever wants early versions gets the newest of all.
fn offer(place: &Path, (file, r, poster): &Posted, early: Option<&Posted>) -> anyhow::Result<()> {
    put_release(place, file, r)?;
    fs::write(place.join("stable.hpo"), poster)?;
    println!("offers HandOS {}, build {}", r.version, r.build);
    let early = early.filter(|(_, e, _)| e.build > r.build);
    if let Some((file, e, _)) = early {
        fs::write(place.join(format!("handos-{}.hup", e.build)), file)?;
        println!("and early, for devices: HandOS {}, build {}", e.version, e.build);
    }
    fs::write(place.join("early.hpo"), early.map_or(poster, |e| &e.2))?;
    Ok(())
}

/// A file that the page with these keys would take, whole, and a firmware for a device; and its poster, which devices
/// with these keys would believe.
pub fn check(path: &Path, known: &[PublicKey]) -> anyhow::Result<Posted> {
    ensure!(!known.is_empty(), "set HANDOS_KEY to the public key that the release is signed with");
    let file = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    let bad = |s: hand_install::Stop| anyhow::anyhow!("{}: {} ({})", path.display(), s.text(), s.name());
    let r = signed::Release::open(file.clone(), known).map_err(bad)?;
    rules::check_release(&r).map_err(bad)?;
    let poster = path.with_extension("hpo");
    let data = fs::read(&poster).with_context(|| format!("cannot read {}: see sign poster", poster.display()))?;
    let fits = known.iter().any(|k| check_poster(&data, &file, k).is_ok());
    ensure!(fits, "{} does not tell of {}", poster.display(), path.display());
    Ok((file, r, data))
}

fn put_release(to: &Path, file: &[u8], r: &signed::Release) -> anyhow::Result<()> {
    fs::create_dir_all(to)?;
    let name = format!("handos-{}.hup", r.build);
    fs::write(to.join(&name), file)?;
    let hash: String = Sha256::digest(file).iter().map(|b| format!("{b:02x}")).collect();
    let about = serde_json::json!({
        "version": r.version, "build": r.build, "file": name, "bytes": file.len(), "sha256": hash,
    });
    fs::write(to.join("release.json"), format!("{about:#}\n"))?;
    Ok(())
}

/// Compiles the module, and looks whether it is what the page expects. Gives its size.
fn build(to: &Path, key: Option<&str>, is_simulated: bool) -> anyhow::Result<u64> {
    let mut c = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo")));
    c.current_dir(root()).args(["build", "--locked", "--release", "--lib", "-p", "hand-install"]);
    c.args(["--target", "wasm32-unknown-unknown", "--target-dir"]).arg(target());
    // Small, without names, and without a word about the PC that built it.
    for line in ["strip='symbols'", "opt-level='s'", "lto=true", "codegen-units=1", "panic='abort'"] {
        c.arg("--config").arg(format!("profile.release.{line}"));
    }
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    let home = home.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cargo")));
    let flags = [Some((root().to_path_buf(), "handos")), home.map(|h| (h, "cargo"))];
    let flags: Vec<String> =
        flags.into_iter().flatten().map(|(p, n)| format!("--remap-path-prefix={}={n}", p.display())).collect();
    c.env("CARGO_ENCODED_RUSTFLAGS", flags.join("\u{1f}"));
    if is_simulated {
        c.args(["--features", "sim"]);
    }
    match key {
        Some(k) => c.env("HANDOS_KEY", k),
        None => c.env_remove("HANDOS_KEY"),
    };
    ensure!(
        c.status().context("cannot start cargo")?.success(),
        "the module was not built. It needs: rustup target add wasm32-unknown-unknown"
    );
    let made = target().join("wasm32-unknown-unknown/release").join(NAME);
    let data = fs::read(&made)?;
    let holds = |what: &str| data.windows(what.len()).any(|w| w == what.as_bytes());
    ensure!(is_simulated || !holds("sim_"), "the simulated chip is in the module for the page");
    for path in ["/home/", "/Users/", ":\\Users\\"] {
        ensure!(!holds(path), "the module names folders of the PC that built it");
    }
    fs::create_dir_all(to.parent().context("no folder")?)?;
    fs::copy(&made, to)?;
    let len = data.len() as u64;
    ensure!(is_simulated || len <= MOST, "{len} bytes, and {MOST} are allowed");
    Ok(len)
}

fn image(build: u32, version: &str, texts: &[&[u8]]) -> Vec<u8> {
    let stamp = Stamp { build, interface: 0x0003_0003 }.to_bytes();
    sim::image("handos-fw", version, &[&[&stamp[..]], texts].concat(), 150_000)
}

/// The page with its real rules for what it may load, a release that is signed with a key for this alone, and devices.
fn test() -> anyhow::Result<()> {
    let dir = target().join("install-test");
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    let (page, data) = (dir.join("www/install"), dir.join("data"));
    fs::create_dir_all(page.join("pkg"))?;
    fs::create_dir_all(&data)?;
    let secret = Secret::from_seed(&[3; Secret::SEED]);
    let key: String = secret.public().iter().map(|b| format!("{b:02x}")).collect();
    ensure!(key.len() == 2 * KEY_LEN);
    build(&page.join("pkg").join(NAME), Some(&key), false)?;
    build(&page.join("sim.wasm"), None, true)?;
    // As it is published today.
    build(&dir.join("without-key.wasm"), None, false)?;

    for e in fs::read_dir(root().join("site/install"))? {
        let e = e?;
        fs::copy(e.path(), page.join(e.file_name()))?;
    }
    fs::copy(root().join("site/style.css"), dir.join("www/style.css"))?;
    let body = fs::read_to_string(root().join("site/install/install.html"))?;
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Install</title>\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{}\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <link rel=\"stylesheet\" href=\"../style.css\"><link rel=\"stylesheet\" href=\"install.css\">\n\
         <script type=\"module\" src=\"install.js\"></script></head><body class=\"wide\"><main>{body}</main></body></html>",
        crate::site::INSTALL
    );
    fs::write(page.join("index.html"), html)?;

    let (firmware, rune) = (image(5, "0.9", &[]), vec![0x5A; 40_000]);
    let part = |b: &[u8]| Part { len: b.len() as u32, interface: 0x0003_0003, sha256: Sha256::digest(b).into() };
    let header = Header::of(BOARD_T_DECK_PRO, 5, "0.9", Some(part(&firmware)), Some(part(&rune))).context("header")?;
    let file = [&secret.seal(&header.to_signed_bytes())[..], &firmware, &rune].concat();
    let r = signed::Release::open(file.clone(), &[secret.public()]).map_err(|s| anyhow::anyhow!(s.name()))?;
    put_release(&page.join("release"), &file, &r)?;
    fs::write(data.join("own.bin"), image(0, "mine", &[rules::GUARD, rules::TRIAL]))?;
    fs::write(data.join("no-guard.bin"), image(0, "mine", &[rules::TRIAL]))?;

    let loader = fs::read(root().join("site/install/loader.bin"))?;
    let put = |f: &mut [u8], at: u32, b: &[u8]| f[at as usize..][..b.len()].copy_from_slice(b);
    let mut maker = vec![0xFF; map::FLASH as usize];
    put(&mut maker, 0, &loader);
    let app = [&[0xAA, 0x50, 0, 0x10][..], &0x1_0000u32.to_le_bytes(), &0x64_0000u32.to_le_bytes(), &[0; 20]].concat();
    put(&mut maker, map::TABLE.at, &app);
    put(&mut maker, 0x1_0000, &sim::image("factory_<b>test", "1.1", &[], 90_000));
    put(&mut maker, map::STORES.at, b"something of the maker's");
    fs::write(data.join("maker.bin"), &maker)?;
    let mut ours = vec![0xFF; map::FLASH as usize];
    put(&mut ours, 0, &loader);
    put(&mut ours, map::TABLE.at, &map::table());
    put(&mut ours, map::OTADATA.at, &FIRST_RECORD);
    put(&mut ours, map::SLOTS[0].at, &image(4, "0.8", &[rules::GUARD, rules::TRIAL]));
    put(&mut ours, map::STORES.at, b"the owner's entries");
    fs::write(data.join("handos.bin"), &ours)?;
    // So that nobody has to guess what the page made: the rules themselves, on the same device.
    let mut page = session::Session::new(&[secret.public()]);
    let mut chip = sim::Sim::new(maker);
    let go = |s: hand_install::Stop| anyhow::anyhow!(s.name());
    page.set_loader(loader).map_err(go)?;
    page.set_release(file).map_err(go)?;
    let yes = hand_install::Yes::REPLACE;
    let choice = session::Choice { own: false, model: rules::Model::V11Audio, yes };
    for (way, task) in [
        (session::Way::Lines, session::Task::Look),
        (session::Way::Same, session::Task::Save { salt: [1; 16] }),
        (session::Way::Same, session::Task::First(choice)),
    ] {
        page.run(way, task, |a| (chip.answer(a), chip.now)).map_err(go)?;
        // The visitor chooses the file that they stored.
        if let Some(copy) = page.copy().map(<[u8]>::to_vec) {
            page.check_saved(&copy).map_err(go)?;
        }
    }
    fs::write(data.join("installed.bin"), &chip.flash)?;

    let mut node = Command::new("node");
    node.arg(root().join("crates/hand-install/tests/page.mjs")).arg(&dir);
    ensure!(node.status().context("the test needs `node`")?.success(), "the page did not pass");
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_versions_are_for_devices_alone() {
        let dir = std::env::temp_dir().join(format!("handos-offer-{}", std::process::id()));
        let secret = Secret::from_seed(&[9; Secret::SEED]);
        let posted = |build: u32| -> Posted {
            let firmware = image(build, "0.9", &[]);
            let sha256 = Sha256::digest(&firmware).into();
            let part = Part { len: firmware.len() as u32, interface: 0x0003_0003, sha256 };
            let header = Header::of(BOARD_T_DECK_PRO, build, "0.9", Some(part), None).unwrap();
            let file = [&secret.seal(&header.to_signed_bytes())[..], &firmware].concat();
            let r = signed::Release::open(file.clone(), &[secret.public()]).map_err(|s| s.name()).unwrap();
            (file, r, vec![build as u8])
        };
        let all = [4, 5, 6].map(posted);
        let read = |name: &str| fs::read(dir.join(name)).unwrap();
        for (early, tells, files) in [(None, 5, 4), (Some(0), 5, 4), (Some(1), 5, 4), (Some(2), 6, 5)] {
            offer(&dir, &all[1], early.map(|i: usize| &all[i])).unwrap();
            assert_eq!((read("stable.hpo"), read("early.hpo")), (vec![5], vec![tells]));
            assert!(read(&format!("handos-{tells}.hup")) == all[usize::from(tells) - 4].0);
            assert!(String::from_utf8(read("release.json")).unwrap().contains("handos-5.hup"));
            assert_eq!(fs::read_dir(&dir).unwrap().count(), files);
            fs::remove_dir_all(&dir).unwrap();
        }
    }
}
