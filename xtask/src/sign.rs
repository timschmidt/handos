//! `cargo xtask sign`: the keys that sign updates, and the update files
//! themselves, which hold a firmware, a Rune image or both.
//!
//! There are two keys, for two signatures that are both needed: Ed25519, and
//! SLH-DSA, which a quantum computer does not break (`hand_update`, module
//! `signature`). They are made together, lie in one file and are used together,
//! so below they are called "the key".
//!
//! What the header says about a part is read from the part, never typed in: the
//! device decides by it what fits together.
//!
//! The private key belongs to the owner alone. It never enters the repository:
//! this command makes and reads it only outside every git work tree. It is not
//! printed, also not in an error message.
use anyhow::{Context, bail, ensure};
use hand_update::{
    BOARD_T_DECK_PRO, Check, HEADER_LEN, Header, KEY_LEN, Kind, NOTES_MAX, Part, Poster, PublicKey, RUNE_KEPT, Secret,
    Stamp, alike, placed,
};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// First line of a key file. The secret bytes follow, and in a third line the
/// public key: a digit that was damaged makes another key, and nobody would
/// notice before a device refuses the update.
const KEY_HEAD: &str = "HandOS private signing keys, Ed25519 and SLH-DSA. Keep this secret and make a copy.\n";
/// The one line of a file from before there were two keys. No release was ever
/// signed with such a key.
const OLD_HEAD: &str = "HandOS private signing key, Ed25519.";
/// A firmware slot of the partition table.
const SLOT: usize = 0x50_0000;
/// What the partition `rune` has for the image.
const RUNE: usize = 0x28_0000 - RUNE_KEPT as usize;
const USAGE: &str = "cargo xtask sign new-key FILE | public-key FILE | \
    update OUT.hup [--firmware FW.bin] [--rune RUNE.bin] --key FILE --build N --version TEXT | \
    poster FILE.hup --key FILE [--notes TEXT-FILE] | \
    show FILE.hup PUBLIC-KEY | \
    rune-place FILE.hup PUBLIC-KEY OUT.bin";

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    match args {
        ["new-key", file] => new_key(Path::new(file)),
        ["public-key", file] => {
            print_public(&read_key(Path::new(file))?.public());
            Ok(())
        }
        ["update", out, rest @ ..] => {
            let (mut firmware, mut rune, mut key, mut build, mut version) = (None, None, None, None, None);
            let mut rest = rest.iter();
            while let Some(name) = rest.next() {
                let value = *rest.next().with_context(|| format!("{name} needs a value"))?;
                let given = match *name {
                    "--firmware" => firmware.replace(value),
                    "--rune" => rune.replace(value),
                    "--key" => key.replace(value),
                    "--build" => build.replace(value),
                    "--version" => version.replace(value),
                    _ => bail!("unknown option {name}\n{USAGE}"),
                };
                ensure!(given.is_none(), "{name} is there twice");
            }
            let key = read_key(Path::new(key.context("--key FILE is missing")?))?;
            let build = build.context("--build N is missing")?.parse().context("--build: a whole number")?;
            let version = version.context("--version TEXT is missing")?;
            let firmware = firmware.map(|f| read_firmware(Path::new(f), build)).transpose()?;
            if let Some(own) = firmware.as_ref().and_then(|f| own_version(&f.0)) {
                // The device says both: one of a file, and the other of what it can go back to.
                ensure!(own == version, "--version: the firmware says that it is {own}, see fw/Cargo.toml");
            }
            let rune = rune.map(|f| read_rune(Path::new(f))).transpose()?;
            sign(Path::new(out), &key, build, version, firmware, rune)
        }
        ["poster", file, "--key", key] => poster(Path::new(file), &read_key(Path::new(key))?, ""),
        ["poster", file, "--key", key, "--notes", notes] => {
            let text = fs::read_to_string(notes).with_context(|| format!("cannot read {notes}"))?;
            poster(Path::new(file), &read_key(Path::new(key))?, text.trim_end())
        }
        ["show", file, public] => {
            describe(Path::new(file), &open_file(Path::new(file), public)?.0);
            println!("whole, and signed twice with that key");
            Ok(())
        }
        ["rune-place", file, public, out] => rune_place(Path::new(file), public, Path::new(out)),
        _ => bail!("{USAGE}"),
    }
}

/// The git work tree or repository that `path` lies in, if any. Links are
/// followed first, so that a link does not hide one.
fn work_tree(path: &Path) -> anyhow::Result<Option<PathBuf>> {
    let full = path.canonicalize().with_context(|| path.display().to_string())?;
    let is_git = |d: &Path| {
        // `.git` is a file in a linked work tree or a submodule. The last
        // check finds a repository without a work tree, or the inside of `.git`.
        fs::symlink_metadata(d.join(".git")).is_ok() || (d.join("HEAD").is_file() && d.join("objects").is_dir())
    };
    Ok(full.ancestors().find(|d| is_git(d)).map(Path::to_path_buf))
}

fn outside_git(dir: &Path) -> anyhow::Result<()> {
    if let Some(tree) = work_tree(dir)? {
        bail!(
            "refused: {} is in the git repository {}, where a private key could be published by mistake. \
             Keep it in a folder outside every repository.",
            dir.display(),
            tree.display()
        );
    }
    Ok(())
}

fn folder(file: &Path) -> &Path {
    file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

fn new_key(file: &Path) -> anyhow::Result<()> {
    outside_git(folder(file))?;
    let mut seed = [0; Secret::SEED];
    getrandom::fill(&mut seed).map_err(|e| anyhow::anyhow!("no random numbers from the system: {e}"))?;
    let public = Secret::from_seed(&seed).public();
    let mut open = OpenOptions::new();
    // Never over an existing file: it could be the only copy of a key.
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let mut f = open.open(file).with_context(|| format!("cannot create {}", file.display()))?;
    f.write_all(format!("{KEY_HEAD}{}\n{}\n", hex(&seed), hex(&public)).as_bytes())?;
    f.sync_all()?;
    println!("Both private keys are in {}.", file.display());
    println!("Whoever has this file can sign firmware for your devices. Without it, no update can be signed.");
    println!("Keep a copy on another medium, one that you will still find and can read in ten years: two memory");
    println!("sticks in two places, or the lines printed on paper.\n");
    print_public(&public);
    Ok(())
}

pub fn read_key(file: &Path) -> anyhow::Result<Secret> {
    let full = file.canonicalize().with_context(|| format!("cannot find {}", file.display()))?;
    outside_git(folder(&full))?;
    let f = File::open(&full).with_context(|| format!("cannot open {}", file.display()))?;
    #[cfg(unix)]
    {
        let mode = std::os::unix::fs::PermissionsExt::mode(&f.metadata()?.permissions());
        ensure!(mode & 0o077 == 0, "refused: other users can read {0}. Correct it with: chmod 600 {0}", file.display());
    }
    let mut text = String::new();
    // Limited, in case it is another file; the contents never go into a message.
    f.take(1024).read_to_string(&mut text).ok().context("not a HandOS key file")?;
    if text.starts_with(OLD_HEAD) {
        bail!("this file has one key, and updates are signed with two now: make a new file with `new-key`");
    }
    let mut lines = text.strip_prefix(KEY_HEAD).context("not a HandOS key file")?.lines();
    let mut next = || lines.next().unwrap_or_default().trim_end().as_bytes();
    let (secret, public) = (unhex(next()), unhex::<KEY_LEN>(next()));
    let key = secret.map(|seed| Secret::from_seed(&seed)).filter(|key| Some(key.public()) == public);
    key.context("the key file is damaged: take your copy")
}

pub fn unhex<const N: usize>(digits: &[u8]) -> Option<[u8; N]> {
    let digit = |c: u8| char::from(c).to_digit(16).map(|d| d as u8);
    let mut out = [0; N];
    for (b, d) in out.iter_mut().zip(digits.chunks(2)) {
        *b = digit(d[0])? << 4 | digit(*d.get(1)?)?;
    }
    (digits.len() == 2 * N).then_some(out)
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn print_public(public: &PublicKey) {
    println!("The public key goes into the firmware:");
    println!("{}", hex(public));
}

/// The bytes of a part, and the interface version that it speaks.
type Content = (Vec<u8>, u32);

fn word(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Whether this is one whole application image for the ESP32-S3: its header, its
/// segments, a checksum at the end of a block of 16, and a SHA-256. (ESP-IDF
/// Programming Guide, "App Image Format".)
fn is_whole_image(data: &[u8]) -> bool {
    // Magic; at 12 the chip's number; at 23 whether there is a hash.
    if data.len() < 24 || data[0] != 0xE9 || data[12..14] != [9, 0] || data[23] != 1 {
        return false;
    }
    let (mut at, mut sum) = (24usize, 0xEF);
    for _ in 0..data[1] {
        let Some(segment) = word(data, at + 4).and_then(|len| data.get(at + 8..)?.get(..len as usize)) else {
            return false;
        };
        sum = segment.iter().fold(sum, |s, b| s ^ b);
        at += 8 + segment.len();
    }
    let end = (at + 1).next_multiple_of(16);
    data.len() == end + 32 && data[end - 1] == sum && Sha256::digest(&data[..end])[..] == data[end..]
}

/// What ESP-IDF's description of the program says, at the start of the first
/// segment.
fn own_version(image: &[u8]) -> Option<String> {
    let about = image.get(32..).filter(|d| word(d, 0) == Some(0xABCD_5432))?.get(16..48)?;
    Some(String::from_utf8_lossy(about.split(|b| *b == 0).next()?).into_owned())
}

/// An update goes to anybody, and folders of the PC that built it say who that
/// was. tools/check_paths.py shows them.
fn no_paths(name: &impl std::fmt::Display, data: &[u8]) -> anyhow::Result<()> {
    let own = std::env::var("HOME").ok().filter(|h| h.len() > 5);
    let names = ["/home/", "/Users/", ":\\Users\\"].into_iter().chain(own.as_deref());
    for n in names {
        let found = data.windows(n.len()).any(|w| w == n.as_bytes());
        ensure!(!found, "{name} names folders of the PC that built it: see tools/check_paths.py");
    }
    Ok(())
}

pub fn read_firmware(file: &Path, build: u32) -> anyhow::Result<Content> {
    let name = file.display();
    let data = fs::read(file).with_context(|| format!("cannot read {name}"))?;
    ensure!(
        !data.starts_with(b"\x7fELF"),
        "{name} is an ELF file; make the image for the slot with `espflash save-image` first"
    );
    ensure!(is_whole_image(&data), "{name} is not a whole firmware image for the ESP32-S3");
    ensure!(data.len() <= SLOT, "{} bytes do not fit a firmware slot of {SLOT}", data.len());
    no_paths(&name, &data)?;
    // Without it the device could not refuse an older firmware.
    let stamp = Stamp::find(&data)
        .with_context(|| format!("{name} does not hold the number of its build (hand_update::Stamp), or two"))?;
    ensure!(stamp.build != 0, "{name} was not built as a release: its build number is 0");
    ensure!(stamp.build == build, "{name} says that it is build {}, not {build}", stamp.build);
    Ok((data, stamp.interface))
}

pub fn read_rune(file: &Path) -> anyhow::Result<Content> {
    let name = file.display();
    let data = fs::read(file).with_context(|| format!("cannot read {name}"))?;
    // As tools/rune_image.py makes it: at 4 the version, at 20 the length of
    // everything but the hash at the end.
    let version = data.starts_with(&hand_rune_abi::image::MAGIC.to_le_bytes()).then(|| word(&data, 4)).flatten();
    let version = version.with_context(|| format!("{name} is not a Rune image of tools/rune_image.py"))?;
    let whole = data.len().checked_sub(32).filter(|&len| len >= 28 && word(&data, 20) == Some(len as u32));
    ensure!(
        whole.is_some_and(|len| Sha256::digest(&data[..len])[..] == data[len..]),
        "{name} is damaged, or not made by tools/rune_image.py"
    );
    ensure!(data.len() <= RUNE, "{} bytes do not fit the {RUNE} for the Rune image", data.len());
    no_paths(&name, &data)?;
    Ok((data, version))
}

pub fn sign(
    out: &Path,
    key: &Secret,
    build: u32,
    version: &str,
    firmware: Option<Content>,
    rune: Option<Content>,
) -> anyhow::Result<()> {
    ensure!(firmware.is_some() || rune.is_some(), "--firmware FILE or --rune FILE is missing");
    ensure!(build != 0, "--build: 0 stands for a firmware that is no release");
    if let (Some((_, f)), Some((_, r))) = (&firmware, &rune) {
        ensure!(
            alike(*f, *r),
            "the firmware speaks version {} of the interface, the Rune image {}: build them together",
            interface(*f),
            interface(*r)
        );
    }
    let part = |c: &Option<Content>| {
        let (data, interface) = c.as_ref()?;
        Some(Part { len: data.len() as u32, interface: *interface, sha256: Sha256::digest(data).into() })
    };
    let header = Header::of(BOARD_T_DECK_PRO, build, version, part(&firmware), part(&rune))
        .context("--version: at most 48 bytes")?;
    let mut file = key.seal(&header.to_signed_bytes()).to_vec();
    for (data, _) in [firmware, rune].into_iter().flatten() {
        file.extend(data);
    }
    // As the device will read it.
    let public = key.public();
    ensure!(open(&file, &public)?.to_signed_bytes() == header.to_signed_bytes(), "the signatures do not verify");

    write_whole(out, &file)?;
    describe(out, &header);
    println!("signed twice, by {}", hex(&public));
    Ok(())
}

/// The small file that tells devices of an update, with what is new in it,
/// beside the update: `handos-12.hpo`.
pub fn poster(file: &Path, key: &Secret, notes: &str) -> anyhow::Result<()> {
    let data = fs::read(file).with_context(|| format!("cannot read {}", file.display()))?;
    let public = key.public();
    let h = open(&data, &public)?;
    let p = Poster::of(h.board, h.build, h.version(), h.file_len(), Sha256::digest(&data).into(), notes);
    let p = p.with_context(|| {
        format!("--notes: at most {NOTES_MAX} bytes of plain text, and {} are there; no tabs", notes.len())
    })?;
    let made = [&key.seal_poster(&p.to_signed_bytes())[..], notes.as_bytes()].concat();
    check_poster(&made, &data, &public)?;
    let out = file.with_extension("hpo");
    write_whole(&out, &made)?;
    println!("{}: tells of version {}, build {}, {} bytes", out.display(), p.version(), p.build, p.file_len);
    Ok(())
}

/// As the device looks at a poster, and at the file that it names.
pub fn check_poster(poster: &[u8], file: &[u8], public: &PublicKey) -> anyhow::Result<u32> {
    let (p, _) = Poster::open(poster, &[*public], BOARD_T_DECK_PRO)
        .map_err(|e| anyhow::anyhow!("the device would refuse this poster: {e:?}"))?;
    let is_same = p.file_len == file.len() as u64 && Sha256::digest(file)[..] == p.sha256;
    ensure!(is_same, "the poster is about another file than this one");
    Ok(p.build)
}

/// Never leaves half a file under this name.
fn write_whole(out: &Path, data: &[u8]) -> anyhow::Result<()> {
    let mut name = out.file_name().context("no name for the file")?.to_os_string();
    name.push(".part");
    let part = out.with_file_name(name);
    let written = fs::write(&part, data).and_then(|()| fs::rename(&part, out));
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written.with_context(|| format!("cannot write {}", out.display()))
}

/// A version of the interface for people.
fn interface(v: u32) -> String {
    format!("{}.{}", v >> 16, v & 0xFFFF)
}

fn describe(file: &Path, h: &Header) {
    println!("{}: version {}, build {}, {} bytes", file.display(), h.version(), h.build, h.file_len());
    for (kind, name) in [(Kind::Firmware, "firmware"), (Kind::Rune, "Rune image")] {
        if let Some(p) = h.part(kind) {
            println!("  {name}: {} bytes, interface {}, SHA-256 {}", p.len, interface(p.interface), hex(&p.sha256));
        }
    }
}

/// The checks of the device on a whole file.
fn open(file: &[u8], public: &PublicKey) -> anyhow::Result<Header> {
    let failed = |e| anyhow::anyhow!("the device would refuse this file: {e:?}");
    let header = Header::open(file, &[*public], BOARD_T_DECK_PRO).map_err(failed)?;
    let mut check = Check::new(header);
    check.add(&file[HEADER_LEN..]).and_then(|()| check.end()).map_err(failed)?;
    Ok(header)
}

fn open_file(file: &Path, public: &str) -> anyhow::Result<(Header, Vec<u8>)> {
    let public = unhex(public.as_bytes()).context("the public key: 128 hexadecimal digits")?;
    let data = fs::read(file).with_context(|| format!("cannot read {}", file.display()))?;
    Ok((open(&data, &public)?, data))
}

/// The whole partition `rune` from an update file, to be written over USB. A
/// release does not start a Rune image without the record of its signature.
fn rune_place(file: &Path, public: &str, out: &Path) -> anyhow::Result<()> {
    let (header, data) = open_file(file, public)?;
    let image = &data[HEADER_LEN + header.start(Kind::Rune) as usize..];
    let record = placed(&data, &header, image).context("there is no Rune image in this file")?;
    let mut place = image.to_vec();
    place.resize(RUNE, 0xFF);
    place.extend(record);
    place.resize(RUNE + RUNE_KEPT as usize, 0xFF);
    write_whole(out, &place)?;
    println!("{}: {} bytes for the partition rune", out.display(), place.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder outside this repository that goes when the test ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("handos-sign-{}-{name}", std::process::id()));
            fs::create_dir_all(&d).unwrap();
            Self(d)
        }
        fn at(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn call(args: &[&str]) -> Result<(), String> {
        run(args).map_err(|e| format!("{e:#}"))
    }

    fn args_of_poster<'a>(hup: &'a str, key: &'a str, notes: Option<&'a str>) -> Vec<&'a str> {
        let mut args = vec!["poster", hup, "--key", key];
        args.extend(notes.iter().flat_map(|n| ["--notes", *n]));
        args
    }

    const BUILT: Stamp = Stamp { build: 12, interface: 3 << 16 | 2 };

    /// An application image with two segments and this stamp.
    fn image(stamp: Stamp) -> Vec<u8> {
        image_with(&stamp.to_bytes())
    }

    fn image_with(stamp: &[u8]) -> Vec<u8> {
        let mut v = vec![0xE9, 2, 2, 0x4F];
        v.resize(12, 0);
        v.extend([9, 0]);
        v.resize(23, 0);
        v.push(1);
        let mut sum = 0xEF;
        for len in [6000u32, 3004] {
            v.extend([0x3C00_0020, len].iter().flat_map(|w: &u32| w.to_le_bytes()));
            let mut data: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
            if len == 6000 {
                data[300..332].copy_from_slice(stamp);
            }
            sum = data.iter().fold(sum, |s, b| s ^ b);
            v.extend(data);
        }
        v.resize((v.len() + 1).next_multiple_of(16) - 1, 0);
        v.push(sum);
        sealed(v)
    }

    fn sealed(mut v: Vec<u8>) -> Vec<u8> {
        let hash = Sha256::digest(&v);
        v.extend(hash);
        v
    }

    fn rune(interface: u32, len: usize) -> Vec<u8> {
        let mut v = b"HRim".to_vec();
        v.extend([interface, 4096, 4096, 0x4381_0100, len as u32, 64].iter().flat_map(|w: &u32| w.to_le_bytes()));
        v.resize(len, 0x5A);
        sealed(v)
    }

    /// What is signed has to fit into the places that `fw/partitions.csv` gives.
    #[test]
    fn the_places_are_those_of_the_table() {
        let table = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fw/partitions.csv");
        let room = crate::gate::sizes::Room::read(&table).unwrap();
        assert_eq!((SLOT as u64, RUNE as u64), (room.slot, room.rune));
    }

    #[test]
    fn a_key_signs_what_the_device_accepts() {
        let d = Folder::new("whole");
        let path = |name| d.at(name).to_str().unwrap().to_owned();
        let (key, bin, rim, hup) = (path("key"), path("fw.bin"), path("rune.bin"), path("fw.hup"));
        call(&["new-key", &key]).unwrap();
        call(&["public-key", &key]).unwrap();
        let (f, r) = (image(BUILT), rune(3 << 16, 5000));
        fs::write(&bin, &f).unwrap();
        fs::write(&rim, &r).unwrap();
        let public = read_key(Path::new(&key)).unwrap().public();
        let part = |data: &[u8], interface| {
            Some(Part { len: data.len() as u32, interface, sha256: Sha256::digest(data).into() })
        };
        let common = ["--key", &key, "--build", "12", "--version", "0.3 test"];
        for (with_f, with_r) in [(true, true), (true, false), (false, true)] {
            let mut args = vec!["update", &hup];
            args.extend(common);
            args.extend(["--firmware", &bin].into_iter().filter(|_| with_f));
            args.extend(["--rune", &rim].into_iter().filter(|_| with_r));
            call(&args).unwrap();
            let file = fs::read(&hup).unwrap();
            let h = Header::open(&file, &[public], BOARD_T_DECK_PRO).unwrap();
            assert_eq!((h.build, h.version(), h.file_len()), (12, "0.3 test", file.len() as u64));
            assert_eq!(h.part(Kind::Firmware), part(&f, BUILT.interface).filter(|_| with_f));
            assert_eq!(h.part(Kind::Rune), part(&r, 3 << 16).filter(|_| with_r));
            let parts = [if with_f { &f[..] } else { &[] }, if with_r { &r[..] } else { &[] }].concat();
            assert_eq!(file[HEADER_LEN..], parts);
            call(&["show", &hup, &hex(&public)]).unwrap();
            assert!(call(&["show", &hup, &hex(&[3; KEY_LEN])]).unwrap_err().contains("Signature"));
            let place = path("place.bin");
            let made = call(&["rune-place", &hup, &hex(&public), &place]);
            assert_eq!(made.is_ok(), with_r, "{made:?}");
            if with_r {
                let p = fs::read(&place).unwrap();
                assert_eq!((p.len(), &p[..r.len()]), (RUNE + RUNE_KEPT as usize, &r[..]));
                assert_eq!(p[RUNE..][..HEADER_LEN], file[..HEADER_LEN]);
                fs::remove_file(&place).unwrap();
            }
            fs::write(&hup, &file[..file.len() - 1]).unwrap();
            assert!(call(&["show", &hup, &hex(&public)]).unwrap_err().contains("Short"));
            assert!(call(&args_of_poster(&hup, &key, None)).unwrap_err().contains("Short"));
            fs::write(&hup, &file).unwrap();
        }
        // What tells of it, beside it.
        call(&args_of_poster(&hup, &key, None)).unwrap();
        let (hpo, text) = (path("fw.hpo"), path("notes"));
        let notes = "Maps come twice as fast.\nAnd more.";
        let whole = fs::read(&hup).unwrap();
        for (written, read) in [(None, ""), (Some(format!("{notes}\n")), notes)] {
            if let Some(w) = &written {
                fs::write(&text, w).unwrap();
            }
            call(&args_of_poster(&hup, &key, written.as_ref().map(|_| &*text))).unwrap();
            let file = fs::read(&hpo).unwrap();
            let (p, n) = Poster::open(&file, &[public], BOARD_T_DECK_PRO).unwrap();
            assert_eq!((p.build, p.version(), p.file_len, n), (12, "0.3 test", whole.len() as u64, read));
            assert_eq!(check_poster(&file, &whole, &public).unwrap(), 12);
            assert!(check_poster(&file, &whole[1..], &public).unwrap_err().to_string().contains("another file"));
        }
        fs::write(&text, "x".repeat(NOTES_MAX + 1)).unwrap();
        assert!(call(&args_of_poster(&hup, &key, Some(&text))).unwrap_err().contains("401 are there"));
        fs::remove_file(&text).unwrap();
        fs::remove_file(&hpo).unwrap();

        // Only the four files: nothing half written is left.
        assert_eq!(fs::read_dir(&d.0).unwrap().count(), 4);

        // The key is never replaced.
        let before = fs::read(&key).unwrap();
        assert!(call(&["new-key", &key]).unwrap_err().contains("cannot create"));
        assert_eq!(fs::read(&key).unwrap(), before);
    }

    /// A work tree, a linked one, a bare repository, a folder deep inside, and
    /// a link that leads into one.
    #[test]
    fn no_key_in_a_repository() {
        let d = Folder::new("git");
        let refused = |file: PathBuf| {
            let e = call(&["new-key", file.to_str().unwrap()]).unwrap_err();
            assert!(e.contains("refused"), "{e}");
            assert!(!file.exists());
        };
        fs::create_dir_all(d.at("tree/.git")).unwrap();
        fs::create_dir_all(d.at("tree/a/b")).unwrap();
        fs::create_dir_all(d.at("linked")).unwrap();
        fs::write(d.at("linked/.git"), "gitdir: ../elsewhere").unwrap();
        fs::create_dir_all(d.at("bare/objects")).unwrap();
        fs::write(d.at("bare/HEAD"), "ref: refs/heads/main").unwrap();
        for at in ["tree/key", "tree/a/b/key", "tree/.git/key", "linked/key", "bare/key", "tree/a/../key"] {
            refused(d.at(at));
        }
        // This repository, also by a relative path.
        refused(Path::new(env!("CARGO_MANIFEST_DIR")).join("key"));
        refused(PathBuf::from("handos-test-key"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.at("tree/a"), d.at("link")).unwrap();
            refused(d.at("link/key"));
            // A key that was copied into a repository, or is reached by a link,
            // is not used either.
            call(&["new-key", d.at("key").to_str().unwrap()]).unwrap();
            fs::copy(d.at("key"), d.at("tree/key")).unwrap();
            std::os::unix::fs::symlink(d.at("tree/key"), d.at("alias")).unwrap();
            for at in ["tree/key", "alias"] {
                assert!(call(&["public-key", d.at(at).to_str().unwrap()]).unwrap_err().contains("refused"));
            }
        }
    }

    #[test]
    fn bad_files_are_refused_without_showing_the_key() {
        let d = Folder::new("bad");
        let key = d.at("key");
        let k = key.to_str().unwrap();
        call(&["new-key", k]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
            fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(call(&["public-key", k]).unwrap_err().contains("chmod 600"));
            fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let good = fs::read_to_string(&key).unwrap();
        let (secret, public) = (good.lines().nth(1).unwrap().to_owned(), good.lines().nth(2).unwrap());
        let cut = format!("{KEY_HEAD}{}\n{public}\n", &secret[..60]);
        let wrong = format!("{KEY_HEAD}x{}\n{public}\n", &secret[1..]);
        let without = format!("{KEY_HEAD}{secret}\n");
        // One digit became another one.
        let other = if secret.ends_with('1') { '2' } else { '1' };
        let damaged = format!("{KEY_HEAD}{}{other}\n{public}\n", &secret[..159]);
        let old = format!("{OLD_HEAD} Keep it secret and make a copy.\n{}\n", &secret[..64]);
        for bad in [&cut, &wrong, &without, &damaged, &old, "", &secret, KEY_HEAD] {
            fs::write(&key, bad).unwrap();
            let e = call(&["public-key", k]).unwrap_err();
            assert!(!e.contains(&secret[1..20]), "the key is in the message");
        }
        fs::write(&key, &good).unwrap();

        let (bin, rim, out) = (d.at("fw.bin"), d.at("rune.bin"), d.at("fw.hup"));
        let (b, r, o) = (bin.to_str().unwrap(), rim.to_str().unwrap(), out.to_str().unwrap());
        let signed = |parts: &[&str], build: &str| {
            let args = [&["update", o][..], parts, &["--key", k, "--build", build, "--version", "1"]].concat();
            call(&args).unwrap_err()
        };
        let good = image(BUILT);
        let changed = |at: usize| {
            let mut v = good.clone();
            v[at] ^= 5;
            v
        };
        let mut large = good.clone();
        large.resize(SLOT + 1, 0);
        for (data, why) in [
            (b"\x7fELF and more, for a while longer".to_vec(), "ELF"),
            (vec![], "not a whole firmware image"),
            (changed(12), "not a whole firmware image"),
            (image_with(&format!("{:32}", "/home/somebody/src/main.rs").into_bytes()), "folders of the PC"),
            (changed(5000), "not a whole firmware image"),
            (good[..good.len() - 1].to_vec(), "not a whole firmware image"),
            (large, "not a whole firmware image"),
            (image_with(&[0; 32]), "does not hold the number"),
            (image(Stamp { build: 13, ..BUILT }), "build 13, not 12"),
            (image(Stamp { build: 0, ..BUILT }), "not built as a release"),
        ] {
            fs::write(&bin, data).unwrap();
            let e = signed(&["--firmware", b], "12");
            assert!(e.contains(why), "{e}");
        }
        // At the start of the first segment: 24 bytes of header, and 8 of its own.
        let mut named = good[..good.len() - 32].to_vec();
        let was = named[32..80].iter().fold(0, |s, b| s ^ b);
        named[32..36].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
        named[48..80].fill(0);
        named[48..51].copy_from_slice(b"1.1");
        *named.last_mut().unwrap() ^= was ^ named[32..80].iter().fold(0, |s, b| s ^ b);
        fs::write(&bin, sealed(named)).unwrap();
        assert!(signed(&["--firmware", b], "12").contains("says that it is 1.1"));
        fs::write(&bin, &good).unwrap();
        let mut damaged = rune(3 << 16, 5000);
        damaged[4000] ^= 1;
        for (data, why) in [
            (good.clone(), "not a Rune image"),
            (b"HRim".to_vec(), "not a Rune image"),
            (damaged, "damaged"),
            (rune(3 << 16, 5000)[..5000].to_vec(), "damaged"),
            (rune(3 << 16, RUNE - 28), "do not fit"),
            (rune(4 << 16, 5000), "build them together"),
        ] {
            fs::write(&rim, data).unwrap();
            let e = signed(&["--firmware", b, "--rune", r], "12");
            assert!(e.contains(why), "{e}");
        }
        assert!(signed(&[], "12").contains("--firmware FILE or --rune FILE"));
        assert!(signed(&["--firmware", b, "--firmware", b], "12").contains("twice"));
        assert!(signed(&["--firmware", b], "x").contains("whole number"));
        assert!(call(&["update", o, "--firmware", b, "--key", k, "--build", "12"]).unwrap_err().contains("--version"));
        let long = "v".repeat(49);
        let args = ["update", o, "--firmware", b, "--key", k, "--build", "12", "--version", &long];
        assert!(call(&args).unwrap_err().contains("48 bytes"));
        assert!(!out.exists());
    }
}
