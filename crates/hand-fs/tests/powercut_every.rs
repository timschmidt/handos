//! A power cut after every sector write of everything that changes a card (the table in the README, "Write ordering
//! and power cuts"), on FAT12, 16, 32 and exFAT, with files in one piece and in many.
//!
//! The writes of a script are recorded once; then the card is put together again one sector at a time and looked at
//! after each by `common/check.rs`, which shares no code with the crate. Always true:
//!
//! * a file or folder the running operation does not touch is as it was;
//! * the one it does touch is as before, as after, or between (what an append has reached so far): never less than
//!   both;
//! * no cluster is free and in a chain, or in two chains.
//!
//! In the middle of a rename two names own one file; the next mount puts that right (`rename_cut.rs` looks closer), so
//! there the card is looked at after a mount.
//!
//! Clusters may be lost. Some of the cards are then used further (written, made longer, deleted), as a device that
//! starts again does, and looked at once more; and some are shown to `fsck -n`.

#[path = "common/check.rs"]
mod check;
mod common;

use std::collections::BTreeMap;
use std::os::unix::fs::FileExt;

use check::{Found, Node, check};
use common::*;
use hand_fs::host::{HostError, OverlayDisk, block_on};
use hand_fs::{BlockDevice, CacheSlot, DirEntry, Error, FsKind, MountOptions, OpenMode, Removal, Sector, Volume};

/// A card that remembers its writes.
struct Log {
    img: Vec<u8>,
    log: Vec<(u32, Sector)>,
}

impl BlockDevice for Log {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        let o = lba as usize * 512;
        let n = buf.len() * 512;
        buf.as_flattened_mut().copy_from_slice(self.img.get(o..o + n).ok_or(HostError::OutOfRange)?);
        Ok(())
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        for (k, s) in buf.iter().enumerate() {
            let at = lba + k as u32;
            let o = at as usize * 512;
            self.img.get_mut(o..o + 512).ok_or(HostError::OutOfRange)?.copy_from_slice(s);
            self.log.push((at, *s));
        }
        Ok(())
    }
    fn sector_count(&self) -> u32 {
        (self.img.len() / 512) as u32
    }
}

type V<'c> = Volume<'c, Log>;
type R = Result<(), Error<HostError>>;

fn sector(img: &[u8], lba: u32) -> Sector {
    img[lba as usize * 512..][..512].try_into().unwrap()
}

/// The volume's own word on whether it was left in order (FAT12 has none).
fn clean(img: &[u8]) -> Option<bool> {
    if &img[3..11] == b"EXFAT   " {
        return Some(img[106] & 2 == 0);
    }
    let fat = usize::from(u16::from_le_bytes([img[14], img[15]])) * 512;
    // FAT32 has no 16-bit FAT length; mkfs writes the type's name for FAT16.
    if img[22..24] == [0, 0] {
        Some(img[fat + 7] & 0x08 != 0)
    } else {
        (&img[54..59] == b"FAT16").then(|| img[fat + 3] & 0x80 != 0)
    }
}

/// `now` is no less than both `old` and `new`.
fn between(old: Option<&Node>, now: Option<&Node>, new: Option<&Node>) -> bool {
    match (old, now, new) {
        (o, n, w) if n == o || n == w => true,
        (_, None, _) => false,
        (o, Some(n), w) => {
            let least = o.map_or(0, |o| o.data.len()).min(w.map_or(0, |w| w.data.len()));
            !n.dir
                && n.data.len() >= least
                && [o, w].into_iter().flatten().any(|x| !x.dir && x.data.starts_with(&n.data))
        }
    }
}

/// The findings of `fsck -n` that a cut may leave.
fn fsck_allows(line: &str) -> bool {
    const OK: &[&str] = &[
        "Truncating file to",
        "File size is",
        "Reclaimed",
        "Free cluster summary",
        "Auto-correcting",
        "FATs differ but appear to be intact",
        "Using first FAT",
        "Orphaned long file name part",
        "found outside a LFN sequence",
        "Maybe the start bit is missing",
        "Not auto-correcting this",
        // An exFAT set that was being made. (`check` finds the entry of a
        // file that existed missing if its checksum is wrong.)
        "of a file is wrong",
        "unknown entry type 0xc",
        "Auto-deleting",
        "Dirty bit is set",
        "Automatically removing dirty bit",
        "Leaving filesystem unchanged",
        "more clusters are allocated",
        "fsck.fat",
        "exfatprogs version",
        "cut.img",
    ];
    let t = line.trim();
    t.is_empty() || t.starts_with('/') || OK.iter().any(|a| t.contains(a))
}

/// Truncating is asked to lose the content.
const TRUNCATE: &str = "truncate and write again";

/// One operation: its name, and the writes that are its own.
struct Step {
    name: String,
    from: usize,
    to: usize,
    /// A rename: the old path and the new one.
    moved: Option<(String, String)>,
}

/// What a run found, each kind once with the first place it was seen at.
#[derive(Default)]
struct Faults(BTreeMap<String, (String, u32)>);

impl Faults {
    fn add(&mut self, step: &str, kind: &str, detail: String) {
        self.0.entry(format!("{step}: {kind}")).or_insert((detail, 0)).1 += 1;
    }
}

struct Run<'a> {
    fmt: Fmt,
    base: &'a [u8],
    slots: usize,
    steps: Vec<Step>,
    end: Vec<u8>,
    log: Vec<(u32, Sector)>,
}

/// What long files leave to be freed is freed.
async fn tidied(vol: &mut V<'_>) -> R {
    loop {
        match vol.tidy_step().await {
            Err(Error::Again) => {}
            r => return r,
        }
    }
}

/// Records a script: each step ends with everything on the card.
struct Script<'v, 'c> {
    vol: &'v mut V<'c>,
    steps: Vec<Step>,
}

impl Script<'_, '_> {
    fn step(&mut self, name: impl Into<String>, f: impl AsyncFnOnce(&mut V<'_>) -> R) {
        let from = self.vol.device().log.len();
        let name = name.into();
        block_on(f(self.vol)).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        block_on(tidied(self.vol)).unwrap();
        block_on(self.vol.flush()).unwrap();
        let to = self.vol.device().log.len();
        self.steps.push(Step { name, from, to, moved: None });
    }

    fn rename(&mut self, what: &str, from: &str, to: &str) {
        self.step(format!("rename {what}"), async |v| v.rename(from, to).await);
        self.steps.last_mut().unwrap().moved = Some((from.into(), to.into()));
    }
}

fn record(fmt: Fmt, base: &[u8], slots: usize, script: impl FnOnce(&mut Script<'_, '_>)) -> Run<'_> {
    let mut c = vec![CacheSlot::EMPTY; slots];
    let dev = Log { img: base.to_vec(), log: vec![] };
    let mut vol = block_on(Volume::mount(dev, &mut c, MountOptions::default())).unwrap();
    let mut s = Script { vol: &mut vol, steps: vec![] };
    script(&mut s);
    let steps = s.steps;
    let d = vol.into_device();
    Run { fmt, base, slots, steps, end: d.img, log: d.log }
}

/// The record of renames, which no step of a script names.
const RECORD: [&str; 2] = ["/.handos", "/.handos/rename.jnl"];

/// What the independent reader finds on `disk`.
fn found(disk: OverlayDisk<'_>, lost: bool) -> Found {
    let disk = std::cell::RefCell::new(disk);
    let read = |l| {
        let mut b = [[0; 512]];
        block_on(disk.borrow_mut().read(l, &mut b)).unwrap();
        b[0]
    };
    looked(&read, lost)
}

fn looked(read: check::Read<'_>, lost: bool) -> Found {
    let mut f = check(read, lost);
    RECORD.iter().for_each(|p| drop(f.nodes.remove(*p)));
    f
}

/// The same after a start of the device with the cut card.
fn mounted(img: &[u8], slots: usize) -> Result<Found, Error<HostError>> {
    let mut disk = OverlayDisk::new(img);
    let mut c = vec![CacheSlot::EMPTY; slots];
    let vol = block_on(Volume::mount(&mut disk, &mut c, MountOptions::default()))?;
    block_on(vol.unmount()).1?;
    Ok(found(disk, false))
}

/// The names the crate itself reads, with their contents.
fn ours(img: &[u8]) -> BTreeMap<String, Node> {
    let mut c = vec![CacheSlot::EMPTY; 8];
    let mut vol = block_on(Volume::mount(OverlayDisk::new(img), &mut c, MountOptions::default())).expect("mounts");
    let mut out = BTreeMap::new();
    block_on(async {
        let mut stack = vec![(String::new(), vol.root())];
        let mut e = DirEntry::new();
        while let Some((p, mut cur)) = stack.pop() {
            while vol.read_dir(&mut cur, &mut e).await.unwrap() {
                let name = format!("{p}/{}", e.name());
                if e.is_dir() {
                    stack.push((name.clone(), vol.dir_cursor(&e).unwrap()));
                    out.insert(name, Node { dir: true, data: vec![] });
                } else {
                    let mut f = vol.open_entry(&e).unwrap();
                    // (A size from nowhere: `was` does not have that file.)
                    let mut data = vec![0; f.size().min(1 << 24) as usize];
                    vol.read_exact_or_eof(&mut f, &mut data).await.unwrap();
                    out.insert(name, Node { dir: false, data });
                }
            }
        }
    });
    RECORD.iter().for_each(|p| drop(out.remove(*p)));
    out
}

impl Run<'_> {
    /// Cut after every write; `after` in so many cards are used further,
    /// and `shown` (about) go to `fsck`.
    fn cut(&self, after: usize, shown: usize) -> Faults {
        let mut faults = Faults::default();
        let mut img = self.base.to_vec();
        let dir = scratch(&format!("every-{}", self.fmt.label()));
        let path = dir.join("cut.img");
        std::fs::write(&path, &img).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        let every = (self.log.len() / shown.max(1)).max(1);
        let mut old = looked(&|l| sector(&img, l), false).nodes;
        for s in &self.steps {
            // The state after it.
            let mut then = img.clone();
            for (lba, d) in &self.log[s.from..s.to] {
                then[*lba as usize * 512..][..512].copy_from_slice(d);
            }
            let whole = looked(&|l| sector(&then, l), true);
            for p in &whole.problems {
                faults.add(&s.name, "not even cut", p.clone());
            }
            let new = whole.nodes;
            for n in s.from..s.to {
                let (lba, d) = &self.log[n];
                img[*lba as usize * 512..][..512].copy_from_slice(d);
                file.write_all_at(d, u64::from(*lba) * 512).unwrap();
                let at = format!("cut {} of {}", n - s.from + 1, s.to - s.from);
                // Marked as in use before anything changes, as clean last.
                let last = n + 1 == s.to;
                let first = n == s.from && !last;
                if let Some(clean) = clean(&img)
                    && ((first && clean) || (last && !clean))
                {
                    faults.add(&s.name, "the volume's mark", format!("{at}: clean {clean}"));
                }
                let now = if s.moved.is_some() {
                    match mounted(&img, self.slots) {
                        Ok(f) => f,
                        Err(e) => {
                            faults.add(&s.name, "the next start", format!("{at}: {e:?}"));
                            continue;
                        }
                    }
                } else {
                    looked(&|l| sector(&img, l), false)
                };
                judge(&mut faults, s, &at, &old, &now, &new);
                if n % after == 0 {
                    self.go_on(&mut faults, &s.name, &at, &img, &now, n);
                }
                if n % every == 0 && s.moved.is_none() {
                    let (ok, out) = fsck(&path, self.fmt.is_exfat());
                    if !ok && let Some(l) = out.lines().find(|l| !fsck_allows(l)) {
                        faults.add(&s.name, "fsck", format!("{at}: {l}"));
                    }
                }
            }
            old = new;
        }
        assert!(img == self.end);
        faults
    }

    /// The device starts again with the cut card and uses it.
    fn go_on(&self, faults: &mut Faults, step: &str, at: &str, img: &[u8], was: &Found, n: usize) {
        let mine = ours(img);
        if mine != was.nodes {
            let p = was.nodes.iter().find(|(p, x)| mine.get(*p) != Some(x)).map(|(p, _)| p);
            let p = p.or_else(|| mine.keys().find(|p| !was.nodes.contains_key(*p)));
            faults.add(step, "the crate reads it otherwise", format!("{at}: {p:?}"));
        }
        let files: Vec<&String> = was.nodes.iter().filter(|(_, x)| !x.dir).map(|(p, _)| p).collect();
        if files.is_empty() {
            return;
        }
        let (longer, gone) = (files[n % files.len()].clone(), files[(n / 7 + 1) % files.len()].clone());
        let mut disk = OverlayDisk::new(img);
        let mut c = vec![CacheSlot::EMPTY; self.slots];
        let r: R = block_on(async {
            let mut vol = Volume::mount(&mut disk, &mut c, MountOptions::default()).await?;
            let cl = vol.cluster_size() as usize;
            let mut f = vol.open("/after the cut.bin", OpenMode::Create).await?;
            vol.write(&mut f, &vec![0xC7; cl * 90]).await?;
            let mut g = vol.open(&longer, OpenMode::ReadWrite).await?;
            g.set_position(g.size());
            vol.write(&mut g, &vec![0xC8; cl * 20]).await?;
            vol.write(&mut f, &vec![0xC7; cl * 90]).await?;
            vol.close(g).await?;
            vol.close(f).await?;
            if gone != longer {
                vol.remove(&gone).await?;
            }
            let mut f = vol.open("/after that.bin", OpenMode::Create).await?;
            vol.write(&mut f, &vec![0xC9; cl * 60]).await?;
            vol.close(f).await
        });
        match r {
            Ok(()) | Err(Error::NoSpace) => {}
            Err(e) => faults.add(step, "used further", format!("{at}: {e:?}")),
        }
        let end = found(disk, false);
        for p in &end.problems {
            faults.add(step, "used further", format!("{at}: {p}"));
        }
        for (p, x) in &was.nodes {
            let same = match end.nodes.get(p) {
                None => *p == gone,
                Some(y) if *p == longer => y.data.starts_with(&x.data),
                Some(y) => x == y,
            };
            if !same {
                faults.add(step, "used further", format!("{at}: {p} was harmed ({longer} longer, {gone} gone)"));
            }
        }
    }
}

type Tree = BTreeMap<String, Node>;

/// The file or folder `at` with all it holds.
fn part<'a>(t: &'a Tree, at: &str) -> BTreeMap<&'a str, &'a Node> {
    let rel = |p: &'a String| p.strip_prefix(at).filter(|r| r.is_empty() || r.starts_with('/'));
    t.iter().filter_map(|(p, n)| Some((rel(p)?, n))).collect()
}

/// What a rename owes at every cut: the file whole under one of its names,
/// and the new name's old file or the new one, whole.
fn renamed(old: &Tree, now: &Tree, (from, to): &(String, String)) -> Result<(), &'static str> {
    let (want, was) = (part(old, from), part(old, to));
    let (a, b) = (part(now, from), part(now, to));
    assert!(!want.is_empty());
    if a != want && b != want {
        Err("whole under neither name")
    } else if !was.is_empty() && b != was && b != want {
        Err("the new name has neither file")
    } else {
        Ok(())
    }
}

fn judge(faults: &mut Faults, s: &Step, at: &str, old: &Tree, now: &Found, new: &Tree) {
    let step = s.name.as_str();
    if let Some(m) = &s.moved
        && let Err(e) = renamed(old, &now.nodes, m)
    {
        faults.add(step, e, at.into());
    }
    for p in &now.problems {
        faults.add(step, "clusters", format!("{at}: {p}"));
    }
    for p in old.keys().chain(new.keys()) {
        let (o, n, w) = (old.get(p), now.nodes.get(p), new.get(p));
        if between(o, n, w) || (step == TRUNCATE && between(None, n, w) && n.is_some()) {
            continue;
        }
        let len = |x: Option<&Node>| x.map_or(-1, |x| x.data.len() as i64);
        let kind = if o == w { "harmed another" } else { "harmed its own" };
        faults.add(step, kind, format!("{at}: {p}: {} then {}, not {}", len(o), len(n), len(w)));
    }
    for (p, x) in &now.nodes {
        // A long name half written or half deleted leaves the short one.
        let half = |t: &Tree, u: &Tree| t.iter().any(|(q, y)| !u.contains_key(q) && y == x);
        if !old.contains_key(p) && !new.contains_key(p) && !half(old, new) && !half(new, old) {
            faults.add(step, "a name from nowhere", format!("{at}: {p}"));
        }
    }
}

fn report(what: &str, f: &Faults) {
    for (k, (d, n)) in &f.0 {
        eprintln!("{what}: {k}: {n} x, first {d}");
    }
}

/// File contents that say where they belong.
fn text(seed: u64, n: usize) -> Vec<u8> {
    Rng(seed | 1).bytes(n)
}

async fn add(vol: &mut V<'_>, path: &str, seed: u64, n: usize) -> R {
    let mut f = vol.open(path, OpenMode::Create).await?;
    f.set_position(f.size());
    vol.write(&mut f, &text(seed, n)).await?;
    vol.close(f).await
}

/// Two files growing by turns: a cluster each, so both end in many pieces.
async fn braid(vol: &mut V<'_>, a: &str, b: &str, seed: u64, turns: usize) -> R {
    let cl = vol.cluster_size() as usize;
    let mut f = vol.open(a, OpenMode::Create).await?;
    let mut g = vol.open(b, OpenMode::Create).await?;
    f.set_position(f.size());
    g.set_position(g.size());
    for i in 0..turns {
        vol.write(&mut f, &text(seed + i as u64, cl)).await?;
        vol.write(&mut g, &text(seed ^ i as u64, cl)).await?;
    }
    vol.close(f).await?;
    vol.close(g).await
}

/// A card with files in one piece, in many, and running backwards.
fn furnish(s: &mut Script<'_, '_>) {
    let cl = s.vol.cluster_size() as usize;
    s.step("furnish: a folder", async |v| v.create_dir("/keep").await);
    s.step("furnish: a hole's file", async |v| add(v, "/low.bin", 1, 330 * cl).await);
    s.step("furnish: in one piece", async |v| add(v, "/keep/whole.bin", 2, 5 * cl + 77).await);
    s.step("furnish: in many", async |v| {
        braid(v, "/keep/thread one of two.bin", "/keep/thread two of two.bin", 3, 40).await
    });
    s.step("furnish: the last", async |v| add(v, "/keep/after.bin", 4, 3 * cl).await);
    // What is added from here on goes to the hole, below its files.
    s.step("furnish: the hole", async |v| v.remove("/low.bin").await);
}

/// Everything that changes a card, each with the layouts that matter.
fn everything(s: &mut Script<'_, '_>) {
    furnish(s);
    let cl = s.vol.cluster_size() as usize;
    let one = "/keep/thread one of two.bin";
    let two = "/keep/thread two of two.bin";
    s.step("create, empty", async |v| {
        let f = v.open("/a name long enough for four entries, or five.bin", OpenMode::CreateNew).await?;
        v.close(f).await
    });
    s.step("create, with data", async |v| add(v, "/new.bin", 10, 9 * cl + 100).await);
    s.step("append, from a high to a low FAT sector", async |v| add(v, "/keep/after.bin", 11, 60 * cl).await);
    s.step("append, by turns", async |v| braid(v, one, two, 12, 70).await);
    s.step("append, one piece to many", async |v| add(v, "/keep/whole.bin", 13, 30 * cl).await);
    s.step("append across many FAT sectors", async |v| add(v, "/new.bin", 14, 400 * cl).await);
    s.step("shorten, in many pieces", async |v| {
        let mut f = v.open(two, OpenMode::ReadWrite).await?;
        v.set_len(&mut f, 7 * cl as u64 + 9).await?;
        v.close(f).await
    });
    s.step("shorten, in one piece", async |v| {
        let mut f = v.open("/new.bin", OpenMode::ReadWrite).await?;
        v.set_len(&mut f, 150 * cl as u64).await?;
        v.close(f).await
    });
    s.step("lengthen by set_len", async |v| {
        let mut f = v.open(two, OpenMode::ReadWrite).await?;
        v.set_len(&mut f, 30 * cl as u64).await?;
        v.close(f).await
    });
    s.step("write beyond the end", async |v| {
        let mut f = v.open(one, OpenMode::ReadWrite).await?;
        f.set_position(f.size() + 6 * cl as u64 + 3);
        v.write(&mut f, b"far out").await?;
        v.close(f).await
    });
    s.step("mkdir", async |v| v.create_dir("/a folder with a long name").await);
    s.step("mkdir in it", async |v| v.create_dir("/a folder with a long name/another folder").await);
    for i in 0..60usize {
        let name = format!("/a folder with a long name/{i} {}.idx", "x".repeat(i * 7 % 60));
        s.step("a folder that grows", async |v| {
            // The next cluster is another file's: the folder is in pieces.
            add(v, "/keep/after.bin", 200 + i as u64, cl).await?;
            add(v, &name, 100 + i as u64, i * 90).await
        });
    }
    s.step("a growing file in a folder that grows", async |v| {
        let mut f = v.open("/a folder with a long name/log.txt", OpenMode::CreateNew).await?;
        for i in 0..30usize {
            v.write(&mut f, &text(300, 700)).await?;
            v.write_entry(&mut f).await?;
            let g = v.open(&format!("/a folder with a long name/{i}.new"), OpenMode::CreateNew).await?;
            v.close(g).await?;
        }
        v.close(f).await
    });
    s.step("a flush in steps", async |v| {
        let mut f = v.open("/steps.bin", OpenMode::Create).await?;
        for i in 0..6 {
            v.write(&mut f, &text(500 + i, 40 * cl + 1)).await?;
            v.write_entry(&mut f).await?;
            v.flush_step().await?;
            v.flush_step().await?;
        }
        while !v.flush_step().await? {}
        Ok(())
    });
    s.step(TRUNCATE, async |v| {
        let mut f = v.open("/steps.bin", OpenMode::Truncate).await?;
        v.write(&mut f, &text(500, 50 * cl)).await?;
        v.close(f).await
    });
    s.step("remove, in one piece", async |v| v.remove("/new.bin").await);
    s.step("remove, in many", async |v| v.remove(one).await);
    s.step("remove and write into its place", async |v| {
        v.remove("/keep/after.bin").await?;
        add(v, "/successor.bin", 16, 100 * cl).await
    });
    s.step("remove a tree", async |v| {
        let (mut buf, mut e) = ([0; 256], DirEntry::new());
        v.remove_tree("/a folder with a long name", &mut buf, &mut e).await.map(|_| ())
    });
    s.step("nothing", async |_| Ok(()));
}

/// Every kind of rename.
fn renames(s: &mut Script<'_, '_>) {
    furnish(s);
    let cl = s.vol.cluster_size() as usize;
    let long = "/keep/thread one of two.bin";
    s.step("furnish: more", async |v| {
        v.create_dir("/a folder with a long name").await?;
        v.create_dir("/a folder with a long name/inner").await?;
        v.create_dir("/d").await?;
        add(v, "/a folder with a long name/one.txt", 30, 900).await?;
        add(v, "/a folder with a long name/inner/two, with a long name.txt", 31, 2 * cl + 5).await?;
        let f = v.open("/empty", OpenMode::CreateNew).await?;
        v.close(f).await
    });
    s.rename("in many pieces", long, "/keep/another long name.bin");
    s.rename("to a short name", "/keep/another long name.bin", "/keep/short");
    s.rename("its case only", "/keep/short", "/keep/SHORT");
    s.rename("its case only, a long name", "/keep/after.bin", "/keep/After.Bin");
    s.rename("in one piece", "/keep/whole.bin", "/keep/one piece, which has a name for three entries.bin");
    s.rename("an empty file", "/empty", "/still empty, by its new name");
    s.rename("over an empty file", "/keep/After.Bin", "/still empty, by its new name");
    s.rename("over a file", "/keep/SHORT", "/keep/thread two of two.bin");
    s.rename("into another folder", "/keep/thread two of two.bin", "/d/moved.bin");
    s.step("furnish: a file again", async |v| add(v, "/keep/new.tmp", 32, 700).await);
    s.rename("over a file in another folder", "/keep/new.tmp", "/d/moved.bin");
    s.step("furnish: an empty file", async |v| {
        let f = v.open("/nothing", OpenMode::CreateNew).await?;
        v.close(f).await
    });
    s.rename("an empty file over a file", "/nothing", "/d/moved.bin");
    // As many entries as its one cluster holds (exFAT: a set of three does
    // not cross a sector): a longer name needs another.
    let exfat = s.vol.kind() == FsKind::ExFat;
    let files = if exfat { cl / 512 * 5 } else { cl / 32 - 2 };
    s.step("furnish: a full folder", async |v| {
        v.create_dir("/full").await?;
        for i in 1..files {
            let f = v.open(&format!("/full/F{i}"), OpenMode::CreateNew).await?;
            v.close(f).await?;
        }
        add(v, "/full/SONG", 33, 2 * cl + 9).await
    });
    let free = block_on(s.vol.free_clusters()).unwrap();
    s.rename("in a full folder", "/full/SONG", "/full/a name for which the folder gets another cluster.mp3");
    assert_eq!(block_on(s.vol.free_clusters()).unwrap(), free - 1, "the folder did not grow");
    s.rename("a folder", "/a folder with a long name", "/folder");
    s.rename("a folder's case", "/folder", "/Folder");
    s.rename("a folder into another", "/Folder", "/keep/a folder with a long name");
    s.rename("a folder out of another", "/keep/a folder with a long name/inner", "/inner");
    // Saved again and again as the device's programs do it, by a file beside
    // it; the names between them move the sets through the sector.
    s.step("furnish: a folder for saves", async |v| v.create_dir("/saves").await);
    for i in 0..10u64 {
        let own = format!("/saves/{i}{}.bin", "o".repeat(i as usize * 5));
        s.step("save, first", async |v| add(v, &own, 40 + i, 600).await);
        s.step("save, beside it", async |v| add(v, "/saves/NEW.TMP", 60 + i, cl + 9).await);
        s.rename("over a file, a save", "/saves/NEW.TMP", &own);
    }
    // The folder is full at some of these, and grows.
    for i in 0..18 {
        s.rename(
            "into a folder that grows",
            &format!("/saves/{}", if i == 0 { "0.bin".into() } else { "z".repeat(20 + i) }),
            &format!("/saves/{}", "z".repeat(21 + i)),
        );
        s.step("furnish: a file in it", async |v| add(v, &format!("/saves/{}{i}", "f".repeat(60)), i as u64, 30).await);
    }
}

const FMTS: [Fmt; 5] =
    [Fmt::Fat(12, 1, 1), Fmt::Fat(16, 1, 4), Fmt::Fat(32, 1, 34), Fmt::ExFat(512, 4), Fmt::ExFat(4096, 24)];

fn image(fmt: Fmt, name: &str) -> Vec<u8> {
    let dir = scratch(&format!("every-{name}-{}", fmt.label()));
    let p = dir.join("fs.img");
    make_image(&p, fmt);
    std::fs::read(p).unwrap()
}

fn all(fmt: Fmt, slots: usize) {
    let base = image(fmt, &format!("all-{slots}"));
    let run = record(fmt, &base, slots, everything);
    let f = run.cut(13, 150);
    eprintln!("{} with {slots} slots: {} cuts", fmt.label(), run.log.len());
    report(&fmt.label(), &f);
    assert!(f.0.is_empty(), "{} kinds of fault", f.0.len());
}

macro_rules! each {
    ($($name:ident: $i:expr, $slots:expr;)*) => {$(
        #[test]
        fn $name() {
            all(FMTS[$i], $slots);
        }
    )*};
}
each! {
    every_cut_fat12: 0, 8;
    every_cut_fat12_two_slots: 0, 2;
    every_cut_fat16: 1, 8;
    every_cut_fat16_two_slots: 1, 2;
    every_cut_fat32: 2, 8;
    every_cut_fat32_two_slots: 2, 2;
    every_cut_exfat: 3, 8;
    every_cut_exfat_two_slots: 3, 2;
    every_cut_exfat_4k: 4, 8;
    every_cut_exfat_4k_four_slots: 4, 4;
}

/// A script of its own, with every number of cache slots from 2 to 8.
fn all_slots(fmt: Fmt, name: &str, script: fn(&mut Script<'_, '_>)) {
    let base = image(fmt, name);
    let mut cuts = 0;
    for slots in 2..=8 {
        let run = record(fmt, &base, slots, script);
        cuts += run.log.len();
        let f = run.cut(3, 60);
        report(&format!("{}, {slots} slots", fmt.label()), &f);
        assert!(f.0.is_empty(), "{slots} slots: {} kinds of fault", f.0.len());
    }
    eprintln!("{}: {cuts} cuts", fmt.label());
}

macro_rules! each_script {
    ($($name:ident: $i:expr, $script:ident;)*) => {$(
        #[test]
        fn $name() {
            all_slots(FMTS[$i], stringify!($script), $script);
        }
    )*};
}
each_script! {
    every_cut_of_a_rename_fat12: 0, renames;
    every_cut_of_a_rename_fat16: 1, renames;
    every_cut_of_a_rename_fat32: 2, renames;
    every_cut_of_a_rename_exfat: 3, renames;
    every_cut_of_a_rename_exfat_4k: 4, renames;
}

/// Random operations on a few files, several open at once.
fn wild(s: &mut Script<'_, '_>, seed: u64) {
    let mut r = Rng(seed * 2 + 1);
    let name = |r: &mut Rng| {
        let d = ["", "/d", "/another folder, with files"][r.below(3) as usize];
        format!(
            "{d}/{}",
            ["a", "b.bin", "a long name.txt", "Ünïcødé – a very long name indeed.wav"][r.below(4) as usize]
        )
    };
    s.step("folders", async |v| {
        v.create_dir("/d").await?;
        v.create_dir("/another folder, with files").await
    });
    for i in 0..45u64 {
        let cl = u64::from(s.vol.cluster_size());
        let what = [0, 1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 14][r.below(12) as usize];
        let p = name(&mut r);
        let size = [r.below(cl * 3), r.below(cl * 40), r.below(cl * 260)][r.below(3) as usize] + 1;
        let there = block_on(s.vol.exists(&p)).unwrap();
        let n = size as usize;
        match what {
            0..4 => s.step(format!("add {n} to {p}"), async |v| add(v, &p, seed * 100 + i, n).await),
            4 => {
                let q = name(&mut r);
                if p != q {
                    let turns = 1 + r.below(50) as usize;
                    s.step(format!("by turns {turns} {p} {q}"), async |v| braid(v, &p, &q, i, turns).await);
                }
            }
            5 | 6 if there => s.step(format!("remove {p}"), async |v| v.remove(&p).await),
            7 if there => s.step(format!("set_len {p}"), async |v| {
                let mut f = v.open(&p, OpenMode::ReadWrite).await?;
                let len = if n.is_multiple_of(2) { f.size() / 2 } else { f.size() + cl * 3 };
                v.set_len(&mut f, len).await?;
                v.close(f).await
            }),
            9 | 10 if there => {
                let q = name(&mut r);
                if p != q {
                    s.rename(&format!("{p} to {q}"), &p, &q);
                }
            }
            11 if there => {
                s.rename(&format!("{p} to a new name"), &p, &format!("/d/{i} {}", "n".repeat(1 + n % 50)));
            }
            _ => s.step(format!("small files {i}"), async |v| {
                for k in 0..6 {
                    let f = v.open(&format!("/d/{i} {k} n{}", "y".repeat(n % 40)), OpenMode::Create).await?;
                    v.close(f).await?;
                }
                Ok(())
            }),
        }
    }
}

/// Files that are freed in steps, while others take the clusters that are free already.
fn long_ones(s: &mut Script<'_, '_>) {
    let cl = s.vol.cluster_size() as usize;
    s.step("furnish: a folder", async |v| v.create_dir("/tree").await);
    s.step("furnish: a small file", async |v| add(v, "/keep.bin", 1, 3 * cl).await);
    for (i, p) in ["/one.bin", "/tree/two.bin", "/three.bin"].into_iter().enumerate() {
        s.step("furnish: a long file", async |v| add(v, p, 2 + i as u64, 1300 * cl).await);
        // Now it is not in one piece.
        s.step("furnish: between", async |v| add(v, "/keep.bin", 9, cl).await);
        s.step("furnish: its end", async |v| add(v, p, 12 + i as u64, 1200 * cl).await);
    }
    s.step("remove, with others in between", async |v| {
        v.remove("/one.bin").await?;
        let (mut steps, mut f) = (0u64, v.open("/between.bin", OpenMode::CreateNew).await?);
        while let Err(e) = v.tidy_step().await {
            assert!(matches!(e, Error::Again), "{e:?}");
            steps += 1;
            v.write(&mut f, &text(70, 3 * cl)).await?;
            v.write_entry(&mut f).await?;
            v.flush().await?;
        }
        assert!(steps > 2, "{steps}");
        v.close(f).await
    });
    s.step("shorten", async |v| {
        let mut f = v.open("/three.bin", OpenMode::ReadWrite).await?;
        v.set_len(&mut f, 9 * cl as u64).await?;
        v.close(f).await
    });
    s.step("remove a tree in steps", async |v| {
        let (mut r, mut buf, mut e) = (Removal::START, [0; 64], DirEntry::new());
        let mut f = v.open("/between.bin", OpenMode::ReadWrite).await?;
        f.set_position(f.size());
        loop {
            match v.remove_tree_step(&mut r, "/tree", &mut buf, &mut e).await {
                Err(Error::Again) => {}
                n => break assert_eq!(n?, 1),
            }
            v.write(&mut f, &text(71, cl)).await?;
            v.write_entry(&mut f).await?;
            v.flush().await?;
        }
        v.close(f).await
    });
}

#[test]
fn every_cut_while_long_files_are_freed_in_steps() {
    for fmt in [FMTS[1], FMTS[2], Fmt::ExFat(512, 8)] {
        let base = image(fmt, "long");
        for slots in [2, 8] {
            let run = record(fmt, &base, slots, long_ones);
            let f = run.cut(7, 60);
            report(&format!("{}, {slots} slots", fmt.label()), &f);
            assert!(f.0.is_empty(), "{} kinds of fault", f.0.len());
        }
    }
}

/// `HANDOS_FS_CUT_SEEDS` for more of them.
#[test]
fn every_cut_of_random_scripts() {
    let seeds = std::env::var("HANDOS_FS_CUT_SEEDS").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
    let mut cuts = 0;
    for fmt in [Fmt::Fat(12, 2, 3), FMTS[1], FMTS[2], FMTS[3], Fmt::ExFat(1024, 8)] {
        let base = image(fmt, "wild");
        for seed in 0..seeds {
            let run = record(fmt, &base, [8, 4, 3, 2][seed as usize % 4], |s| wild(s, seed));
            cuts += run.log.len();
            let f = run.cut(17, 30);
            report(&format!("{} seed {seed}", fmt.label()), &f);
            assert!(f.0.is_empty(), "{} seed {seed}", fmt.label());
        }
    }
    println!("{cuts} cuts");
}

// ------------------------------------------------------- one fault each

/// Run `script` on a new card and expect nothing wrong at any cut.
fn sound(fmt: Fmt, name: &str, slots: usize, script: impl FnOnce(&mut Script<'_, '_>)) {
    let base = image(fmt, name);
    let f = record(fmt, &base, slots, script).cut(1, 40);
    report(name, &f);
    assert!(f.0.is_empty(), "{:?}", f.0);
}

/// Found on 2026-12-25 by reading, reproduced on 2026-12-26: on exFAT the FAT
/// sector with the link to a file's new cluster could reach the card before
/// the bitmap sector that marks it used. After a power cut in between, the
/// next file was given the cluster, and deleting either file freed the
/// other's.
#[test]
fn regress_exfat_link_reached_the_card_before_the_bitmap() {
    sound(FMTS[3], "bitmap", 8, |s| {
        let cl = s.vol.cluster_size() as usize;
        s.step("furnish", async |v| braid(v, "/a.bin", "/b.bin", 1, 4).await);
        s.step("append", async |v| braid(v, "/a.bin", "/b.bin", 2, 90).await);
        s.step("append to one", async |v| add(v, "/a.bin", 3, 200 * cl).await);
    });
}

/// Found on 2026-12-26: a folder that grew into another FAT sector had the
/// link to its new cluster written before that cluster's own entry. After a
/// power cut in between the next file was given a piece of the folder. (The
/// same fault in files was fixed the day before.)
#[test]
fn regress_folder_growth_cut_left_a_link_to_a_free_cluster() {
    for fmt in [FMTS[1], FMTS[2], FMTS[3]] {
        sound(fmt, "folder", 8, |s| {
            let cl = s.vol.cluster_size() as usize;
            s.step("furnish: a folder", async |v| v.create_dir("/d").await);
            // The folder's next clusters lie in other FAT sectors.
            for i in 0..12usize {
                s.step("furnish: a file", async |v| add(v, "/a.bin", i as u64, 120 * cl).await);
                s.step("grow", async |v| {
                    for k in 0..4 {
                        let f = v.open(&format!("/d/a long name {i} {k}.txt"), OpenMode::CreateNew).await?;
                        v.close(f).await?;
                    }
                    Ok(())
                });
            }
        });
    }
}

/// Found on 2026-12-26: a FAT12 entry that crosses a sector, half written, is
/// a link into another file or beyond the card.
#[test]
fn regress_fat12_entry_parted_by_a_power_cut() {
    sound(FMTS[0], "fat12", 8, |s| {
        let cl = s.vol.cluster_size() as usize;
        s.step("furnish", async |v| add(v, "/a.bin", 1, 10 * cl).await);
        s.step("append", async |v| add(v, "/a.bin", 2, 800 * cl).await);
        // A full card: what is not handed out is not counted as free either.
        let was = std::cell::Cell::new(0);
        s.step("fill", async |v| {
            let free = v.free_clusters().await? as usize;
            was.set(free);
            add(v, "/b.bin", 3, free * cl).await?;
            assert_eq!(v.free_clusters().await?, 0);
            Ok(())
        });
        s.step("empty", async |v| {
            v.remove("/b.bin").await?;
            assert_eq!(v.free_clusters().await? as usize, was.get());
            Ok(())
        });
    });
}

/// Five files of three entries each, then `last`: its set would start in the
/// last slot of a sector.
fn to_the_edge(s: &mut Script<'_, '_>) {
    s.step("furnish: a folder", async |v| v.create_dir("/d").await);
    for i in 0..5 {
        s.step("furnish: a file", async |v| add(v, &format!("/d/{i}.txt"), i, 100).await);
    }
}

/// Found on 2026-12-26 (random script 21): a folder went on in a cluster
/// lower on the card, and the sector there was written before the one the
/// folder went on from. After a power cut in between, entries stood behind
/// the folder's end; the next new file brought them back to light.
#[test]
fn regress_folder_sectors_reached_the_card_in_the_wrong_order() {
    for fmt in [FMTS[1], FMTS[3]] {
        sound(fmt, "order", 8, |s| {
            let cl = s.vol.cluster_size() as usize;
            s.step("furnish: a gap to be", async |v| add(v, "/low", 1, 8 * cl).await);
            s.step("furnish: a folder", async |v| v.create_dir("/d").await);
            let free = block_on(s.vol.free_clusters()).unwrap() as usize;
            s.step("furnish: a full card", async |v| add(v, "/rest", 2, (free - 2) * cl).await);
            s.step("furnish: the gap", async |v| v.remove("/low").await);
            for i in 0..6 {
                s.step("new files", async |v| {
                    for k in 0..7 {
                        let p = format!("/d/{i} {k} of a longer name");
                        let f = v.open(&p, OpenMode::CreateNew).await?;
                        v.close(f).await?;
                    }
                    Ok(())
                });
            }
        });
    }
}

/// Found on 2026-12-26: an exFAT entry set whose first two entries lie in two
/// sectors (1 of 16), changed by a recording's checkpoint and cut in between,
/// has a wrong checksum: the whole file was gone, on the device and on a
/// computer, whose repair deletes it.
#[test]
fn regress_exfat_entry_set_parted_by_a_power_cut() {
    for fmt in [FMTS[3], FMTS[4]] {
        sound(fmt, "set", 8, |s| {
            to_the_edge(s);
            s.step("furnish: the last", async |v| add(v, "/d/last.txt", 9, 5_000).await);
            s.step("furnish: a folder there", async |v| {
                for i in 6..9 {
                    let f = v.open(&format!("/d/{i}.txt"), OpenMode::CreateNew).await?;
                    v.close(f).await?;
                }
                v.create_dir("/d/sub").await
            });
            for i in 0..4 {
                s.step("append", async |v| add(v, "/d/last.txt", 10 + i, 3_000).await);
            }
            for i in 0..12 {
                s.step("grow the folder there", async |v| add(v, &format!("/d/sub/{i}.txt"), i, 600).await);
            }
        });
    }
}

/// The same set placed there by another computer: it cannot be written in one
/// piece, but the device still reads the file after a cut (its entries are
/// each whole, and the name's hash says that they belong together).
#[test]
fn regress_exfat_set_of_another_computer_parted_by_a_power_cut() {
    // `low`: the second half in a cluster before the first's.
    for (folder, slots, low) in
        [(false, 8, false), (false, 2, false), (true, 8, false), (false, 8, true), (false, 2, true)]
    {
        let fmt = if low { FMTS[3] } else { FMTS[4] };
        let base = image(fmt, "foreign");
        let run = record(fmt, &base, 8, |s| {
            if low {
                s.step("furnish: a gap to be", async |v| add(v, "/low", 1, 6_000).await);
            }
            to_the_edge(s);
            if low {
                s.step("furnish: the gap", async |v| v.remove("/low").await);
            }
            s.step("furnish: the last", async |v| {
                if folder { v.create_dir("/d/Zuletzt").await } else { add(v, "/d/Zuletzt", 9, 5_000).await }
            });
        });
        // Its three entries one slot back, over the one left out.
        let mut img = run.end;
        let find = |name: &str| {
            let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            img.windows(name.len()).position(|w| w == name).unwrap() - 2 - 64
        };
        let (at, edge) = (find("Zuletzt"), find("4.txt") / 512 * 512 + 480);
        assert_eq!((at % 512, img[at], img[edge], at < edge), (0, 0x85, 0x05, low));
        img.copy_within(at..at + 32, edge);
        img.copy_within(at + 32..at + 96, at);
        img[at + 64..at + 96].fill(0);
        let whole = ours(&img);
        assert_eq!(whole.len(), 7);

        let run = record(fmt, &img, slots, |s| {
            // (128 entries fill the folder's first cluster.)
            for i in 0..if folder { 50 } else { 12 } {
                s.step("write", async |v| {
                    let p = if folder { format!("/d/Zuletzt/{i}.txt") } else { "/d/Zuletzt".into() };
                    add(v, &p, 20 + i, 700).await
                });
            }
            if !folder {
                for i in 0..3 {
                    s.step("beside it", async |v| add(v, "/d/NEW.TMP", 50 + i, 900).await);
                    s.rename("over it", "/d/NEW.TMP", "/d/Zuletzt");
                }
                s.rename("it", "/d/Zuletzt", "/d/anders");
                s.rename("back", "/d/anders", "/d/Zuletzt");
            }
        });
        let (steps, log) = (run.steps, run.log);
        let mut parted = 0;
        for s in &steps {
            let (old, mut then) = (ours(&img), img.clone());
            for (lba, d) in &log[s.from..s.to] {
                then[*lba as usize * 512..][..512].copy_from_slice(d);
            }
            let new = ours(&then);
            for (lba, d) in &log[s.from..s.to] {
                img[*lba as usize * 512..][..512].copy_from_slice(d);
                let now = ours(&img);
                for p in old.keys() {
                    assert!(between(old.get(p), now.get(p), new.get(p)), "{}: {p}", s.name);
                }
                if let Some(m) = &s.moved {
                    assert_eq!(renamed(&old, &now, m), Ok(()), "{}", s.name);
                }
                parted += u32::from(!looked(&|l| sector(&img, l), false).nodes.contains_key("/d/Zuletzt"));
            }
        }
        assert!(parted > 0, "no cut parted it");
    }
}
