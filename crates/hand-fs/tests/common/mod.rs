//! Shared helpers for the integration tests.
//!
//! With the feature `tools`, images come from `mkfs.fat` and `mkfs.exfat`, every image is checked by `fsck` at the
//! end and FAT files are read back by mtools: programs that share no code with this crate. Without it the crate
//! makes its own images and nothing else looks at them, so that the tests run anywhere; the ignored test
//! `the_programs_are_here` (`format.rs`) says so in every run.
#![allow(dead_code)]

use std::path::Path;
use std::process::Command;

use hand_fs::host::{FileDisk, HostError, blank, block_on};
use hand_fs::{CacheSlot, FsKind, MountOptions, Volume};
use hand_testkit::{Scratch, tool};

pub type Vol<'c> = Volume<'c, FileDisk>;
pub type FsErr = hand_fs::Error<HostError>;

/// Compare with the programs of the PC.
pub const TOOLS: bool = cfg!(feature = "tools");

/// A folder that goes when the test ends: keep the value.
pub fn scratch(name: &str) -> Scratch {
    Scratch::new(name)
}

/// Fails unless exfatprogs is at least `major.minor`: `dump.exfat` lists folders since 1.4.
pub fn need_exfatprogs(major: u32, minor: u32) {
    let o = tool("mkfs.exfat").arg("-V").output().unwrap();
    let text = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    let digits = text.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap_or(0));
    let have: Vec<u32> = digits.take(2).collect();
    assert!(have >= vec![major, minor], "these tests need exfatprogs {major}.{minor} or newer: {text}");
}

fn run(cmd: &mut Command) -> (bool, String) {
    let o = cmd.output().expect("spawn");
    let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&o.stderr));
    (o.status.success(), s)
}

/// File-system flavours used by the tests.
#[derive(Clone, Copy, Debug)]
pub enum Fmt {
    /// FAT with (bits, sectors per cluster, size in MiB).
    Fat(u8, u8, u32),
    /// exFAT with (cluster bytes, size in MiB).
    ExFat(u32, u32),
}

impl Fmt {
    pub fn is_exfat(self) -> bool {
        matches!(self, Fmt::ExFat(..))
    }
    pub fn label(self) -> String {
        match self {
            Fmt::Fat(b, s, m) => format!("fat{b}-s{s}-{m}m"),
            Fmt::ExFat(c, m) => format!("exfat-c{c}-{m}m"),
        }
    }
}

/// The standard matrix: FAT12/16/32 with several cluster sizes and exFAT.
pub fn matrix() -> Vec<Fmt> {
    vec![
        Fmt::Fat(12, 1, 2),
        Fmt::Fat(12, 8, 8),
        Fmt::Fat(16, 1, 16),
        Fmt::Fat(16, 8, 64),
        Fmt::Fat(32, 1, 64),
        Fmt::Fat(32, 8, 300),
        Fmt::ExFat(512, 16),
        Fmt::ExFat(4096, 64),
        Fmt::ExFat(32768, 128),
    ]
}

/// Create a sparse image and format it.
pub fn make_image(path: &Path, fmt: Fmt) {
    let mib = match fmt {
        Fmt::Fat(_, _, m) | Fmt::ExFat(_, m) => u64::from(m),
    };
    if !TOOLS {
        let (kind, cluster) = match fmt {
            Fmt::Fat(12, s, _) => (FsKind::Fat12, u32::from(s)),
            Fmt::Fat(16, s, _) => (FsKind::Fat16, u32::from(s)),
            Fmt::Fat(_, s, _) => (FsKind::Fat32, u32::from(s)),
            Fmt::ExFat(c, _) => (FsKind::ExFat, c / 512),
        };
        blank(kind, cluster, (mib * 2048) as u32).save(path).unwrap();
        return;
    }
    let f = std::fs::File::create(path).unwrap();
    f.set_len(mib << 20).unwrap();
    drop(f);
    let (ok, out) = match fmt {
        Fmt::Fat(bits, spc, _) => run(tool("mkfs.fat")
            .args(["-F", &bits.to_string(), "-s", &spc.to_string(), "-n", "HANDOSTEST", "-i", "1234ABCD"])
            .arg(path)),
        Fmt::ExFat(c, _) => {
            let c = c.to_string();
            run(tool("mkfs.exfat").args(["-q", "-P", "none", "-L", "HANDOSTEST", "-c", &c]).arg(path))
        }
    };
    assert!(ok, "mkfs failed for {fmt:?}: {out}");
}

/// `fsck -n`; returns (clean, output). Without the tools: clean.
pub fn fsck(path: &Path, exfat: bool) -> (bool, String) {
    if !TOOLS {
        return (true, String::new());
    }
    if exfat { run(tool("fsck.exfat").arg("-n").arg(path)) } else { run(tool("fsck.fat").arg("-n").arg(path)) }
}

pub fn assert_fsck(path: &Path, exfat: bool) {
    let (ok, out) = fsck(path, exfat);
    assert!(ok, "fsck reports problems on {}:\n{out}", path.display());
}

/// mtools: copy a host file into a FAT image.
pub fn mcopy_in(img: &Path, host: &Path, dest: &str) {
    let (ok, out) = run(tool("mcopy").arg("-n").arg("-o").arg("-i").arg(img).arg(host).arg(format!("::{dest}")));
    assert!(ok, "mcopy {} -> {dest}: {out}", host.display());
}

/// mtools: create a directory in a FAT image.
pub fn mmd(img: &Path, dir: &str) {
    let (ok, out) = run(tool("mmd").arg("-i").arg(img).arg(format!("::{dir}")));
    assert!(ok, "mmd {dir}: {out}");
}

/// mtools: delete a file.
pub fn mdel(img: &Path, file: &str) {
    let (ok, out) = run(tool("mdel").arg("-i").arg(img).arg(format!("::{file}")));
    assert!(ok, "mdel {file}: {out}");
}

/// mtools: read a file out of a FAT image.
pub fn mread(img: &Path, file: &str) -> Vec<u8> {
    let o = tool("mtype").arg("-i").arg(img).arg(format!("::{file}")).output().unwrap();
    assert!(o.status.success(), "mtype {file}: {}", String::from_utf8_lossy(&o.stderr));
    o.stdout
}

/// `dump.exfat -s dir`: the raw text listing of a directory.
pub fn exfat_dump_dir(img: &Path, dir: &str) -> String {
    need_exfatprogs(1, 4);
    let (_, out) = run(tool("dump.exfat").arg("-s").arg(dir).arg(img));
    out
}

/// Deterministic xorshift RNG.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }
    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

/// Names exercising several scripts.
pub fn unicode_name(i: usize) -> String {
    const PARTS: &[&str] = &[
        "Пётр Ильич Чайковский",
        "Σύμφωνα με τον Αριστοτέλη",
        "Ünïcødé Ŝtrïng ĂăĄą",
        "日本語のファイル名",
        "Mixed Case Long File Name",
        "émoji 😀 and more",
        "Ǆemal Ǉubica",
        "ẞtraße",
    ];
    format!("{} {:05}.flac", PARTS[i % PARTS.len()], i)
}

pub fn cache() -> Vec<CacheSlot> {
    vec![CacheSlot::EMPTY; 8]
}

/// Mount an image file read/write (default options), with a directory
/// cache for the path walk (as the firmware mounts the card).
pub fn mount<'c>(path: &Path, cache: &'c mut [CacheSlot]) -> Vol<'c> {
    let mut dev = FileDisk::open(path).unwrap();
    dev.elide_zero_writes = true;
    let mut vol = block_on(Volume::mount(dev, cache, MountOptions::default())).expect("mount");
    vol.set_walk_cache(Box::leak(Box::new(hand_fs::WalkCache::EMPTY)));
    vol
}

pub fn unmount(vol: Vol<'_>) {
    let (_, r) = block_on(vol.unmount());
    r.expect("unmount");
}

/// Read a whole file through hand-fs.
pub fn read_all(vol: &mut Vol<'_>, path: &str) -> Result<Vec<u8>, FsErr> {
    block_on(async {
        let mut f = vol.open(path, hand_fs::OpenMode::Read).await?;
        let mut out = vec![0u8; f.size() as usize];
        let n = vol.read_exact_or_eof(&mut f, &mut out).await?;
        assert_eq!(n as u64, f.size());
        Ok(out)
    })
}

/// Write a whole file through hand-fs in chunks of varying size.
pub fn write_all(vol: &mut Vol<'_>, path: &str, data: &[u8], rng: &mut Rng) -> Result<(), FsErr> {
    block_on(async {
        let mut f = vol.open(path, hand_fs::OpenMode::Truncate).await?;
        let mut off = 0;
        while off < data.len() {
            let n = match rng.below(4) {
                0 => 1 + rng.below(700) as usize,
                1 => 512 * (1 + rng.below(16) as usize),
                2 => 1 + rng.below(70_000) as usize,
                _ => 4096,
            }
            .min(data.len() - off);
            vol.write(&mut f, &data[off..off + n]).await?;
            off += n;
        }
        vol.close(f).await
    })
}

/// List a directory: (name, is_dir, size).
pub fn list(vol: &mut Vol<'_>, path: &str) -> Vec<(String, bool, u64)> {
    block_on(async {
        let mut cur = vol.open_dir(path).await.expect("open_dir");
        let mut e = hand_fs::DirEntry::new();
        let mut v = Vec::new();
        while vol.read_dir(&mut cur, &mut e).await.expect("read_dir") {
            v.push((e.name().to_string(), e.is_dir(), e.size()));
        }
        v
    })
}
