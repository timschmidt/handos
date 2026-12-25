//! `cargo xtask sign`: the key that signs firmware updates, and the update
//! files themselves.
//!
//! The private key belongs to the owner alone. It never enters the repository:
//! this command makes and reads it only outside every git work tree. It is not
//! printed, also not in an error message.
use anyhow::{Context, bail, ensure};
use ed25519_dalek::{Signer, SigningKey};
use hand_update::{BOARD_T_DECK_PRO, HEADER_LEN, Header};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// First line of a key file; the key follows as 64 hexadecimal digits.
const KEY_HEAD: &str = "HandOS private signing key, Ed25519. Keep it secret and make a copy.\n";
/// A firmware slot of the partition table.
const SLOT: usize = 4 << 20;

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    match args {
        ["new-key", file] => new_key(Path::new(file)),
        ["public-key", file] => {
            print_public(&read_key(Path::new(file))?);
            Ok(())
        }
        ["image", image, out, rest @ ..] => {
            let (mut key, mut build, mut version) = (None, None, None);
            let mut rest = rest.iter();
            while let Some(name) = rest.next() {
                let value = *rest.next().with_context(|| format!("{name} needs a value"))?;
                match *name {
                    "--key" => key = Some(value),
                    "--build" => build = Some(value.parse().context("--build: a whole number")?),
                    "--version" => version = Some(value),
                    _ => bail!("unknown option {name}"),
                }
            }
            let key = read_key(Path::new(key.context("--key FILE is missing")?))?;
            let build = build.context("--build N is missing")?;
            sign(Path::new(image), Path::new(out), &key, build, version.context("--version TEXT is missing")?)
        }
        _ => bail!(
            "cargo xtask sign new-key FILE | public-key FILE | image IN.bin OUT.hup --key FILE --build N --version TEXT"
        ),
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
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(|e| anyhow::anyhow!("no random numbers from the system: {e}"))?;
    let key = SigningKey::from_bytes(&seed);
    let mut open = OpenOptions::new();
    // Never over an existing file: it could be the only copy of a key.
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let mut f = open.open(file).with_context(|| format!("cannot create {}", file.display()))?;
    f.write_all(format!("{KEY_HEAD}{}\n", hex(&seed)).as_bytes())?;
    f.sync_all()?;
    println!("The private key is in {}.", file.display());
    println!("Whoever has this file can sign firmware for your devices. Without it, no update can be signed:");
    println!("keep a copy on another medium.\n");
    print_public(&key);
    Ok(())
}

fn read_key(file: &Path) -> anyhow::Result<SigningKey> {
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
    let digits = text.strip_prefix(KEY_HEAD).context("not a HandOS key file")?.trim_end().as_bytes();
    let digit = |c: u8| char::from(c).to_digit(16).map(|d| d as u8);
    let mut seed = [0; 32];
    ensure!(digits.len() == 64, "the key file is damaged");
    for (b, d) in seed.iter_mut().zip(digits.chunks(2)) {
        let (high, low) = digit(d[0]).zip(digit(d[1])).context("the key file is damaged")?;
        *b = high << 4 | low;
    }
    Ok(SigningKey::from_bytes(&seed))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn print_public(key: &SigningKey) {
    let public = key.verifying_key().to_bytes();
    println!("The public key goes into the firmware:");
    println!("{}", hex(&public));
}

fn sign(image: &Path, out: &Path, key: &SigningKey, build: u32, version: &str) -> anyhow::Result<()> {
    let data = fs::read(image).with_context(|| format!("cannot read {}", image.display()))?;
    ensure!(
        !data.starts_with(b"\x7fELF"),
        "{} is an ELF file; make the image for the slot with `espflash save-image` first",
        image.display()
    );
    // The header of an application image: magic, and the chip's number at 12.
    ensure!(
        data.len() > 24 && data[0] == 0xE9 && data[12..14] == [9, 0],
        "{} is not a firmware image for the ESP32-S3",
        image.display()
    );
    ensure!(data.len() <= SLOT, "{} bytes do not fit a firmware slot of {SLOT}", data.len());
    let header = Header::new(BOARD_T_DECK_PRO, build, version, data.len() as u32, Sha256::digest(&data).into())
        .context("--version: at most 48 bytes")?;
    let signed = header.to_signed_bytes();
    let mut file = signed.to_vec();
    file.extend(key.sign(&signed).to_bytes());
    file.extend(&data);
    // As the device will read it.
    let back = Header::open(&file[..HEADER_LEN], &[key.verifying_key().to_bytes()], BOARD_T_DECK_PRO);
    ensure!(back == Ok(header), "the signature does not verify");

    let mut name = out.file_name().context("no name for the update file")?.to_os_string();
    name.push(".part");
    let part = out.with_file_name(name);
    let written = fs::write(&part, &file).and_then(|()| fs::rename(&part, out));
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written.with_context(|| format!("cannot write {}", out.display()))?;
    println!("{}: version {version}, build {build}, {} bytes, signed by", out.display(), data.len());
    println!("{}", hex(&key.verifying_key().to_bytes()));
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

    fn image() -> Vec<u8> {
        let mut v = vec![0xE9, 5, 2, 0x3F];
        v.resize(12, 0);
        v.extend([9, 0]);
        v.extend((0..9000u32).map(|i| (i * 7) as u8));
        v
    }

    #[test]
    fn a_key_signs_what_the_device_accepts() {
        let d = Folder::new("whole");
        let (key, bin, hup) = (d.at("key"), d.at("fw.bin"), d.at("fw.hup"));
        let (key, bin, hup) = (key.to_str().unwrap(), bin.to_str().unwrap(), hup.to_str().unwrap());
        call(&["new-key", key]).unwrap();
        call(&["public-key", key]).unwrap();
        fs::write(bin, image()).unwrap();
        call(&["image", bin, hup, "--key", key, "--build", "12", "--version", "0.3 test"]).unwrap();
        let file = fs::read(hup).unwrap();
        let public = read_key(Path::new(key)).unwrap().verifying_key().to_bytes();
        let h = Header::open(&file, &[public], BOARD_T_DECK_PRO).unwrap();
        assert_eq!((h.build, h.version(), h.image_len as usize), (12, "0.3 test", image().len()));
        assert_eq!(file[HEADER_LEN..], image());
        assert_eq!(h.sha256, <[u8; 32]>::from(Sha256::digest(image())));
        // Only the three files: nothing half written is left.
        assert_eq!(fs::read_dir(&d.0).unwrap().count(), 3);

        // The key is never replaced.
        let before = fs::read(key).unwrap();
        assert!(call(&["new-key", key]).unwrap_err().contains("cannot create"));
        assert_eq!(fs::read(key).unwrap(), before);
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
        let secret = good.lines().nth(1).unwrap().to_owned();
        let cut = format!("{KEY_HEAD}{}", &secret[..60]);
        let wrong = format!("{KEY_HEAD}{}", secret.replacen(&secret[..1], "x", 1));
        for bad in [cut.as_str(), wrong.as_str(), "", &secret, KEY_HEAD] {
            fs::write(&key, bad).unwrap();
            let e = call(&["public-key", k]).unwrap_err();
            assert!(!e.contains(&secret[1..20]), "the key is in the message");
        }
        fs::write(&key, &good).unwrap();

        let (bin, out) = (d.at("fw.bin"), d.at("fw.hup"));
        let mut other_chip = image();
        other_chip[12] = 5;
        let mut large = image();
        large.resize(SLOT + 1, 0);
        for (data, why) in [
            (b"\x7fELF and more, for a while longer".to_vec(), "ELF"),
            (vec![], "not a firmware image"),
            (other_chip, "not a firmware image"),
            (large, "do not fit"),
        ] {
            fs::write(&bin, data).unwrap();
            let (b, o) = (bin.to_str().unwrap(), out.to_str().unwrap());
            let e = call(&["image", b, o, "--key", k, "--build", "1", "--version", "1"]).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        fs::write(&bin, image()).unwrap();
        let (b, o) = (bin.to_str().unwrap(), out.to_str().unwrap());
        assert!(call(&["image", b, o, "--key", k, "--build", "1"]).unwrap_err().contains("--version"));
        assert!(call(&["image", b, o, "--build", "x"]).is_err());
        let long = "v".repeat(49);
        assert!(call(&["image", b, o, "--key", k, "--build", "1", "--version", &long]).is_err());
        assert!(!out.exists());
    }
}
