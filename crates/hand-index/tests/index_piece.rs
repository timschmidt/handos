//! What looking up a folder's index costs on the card, in sector reads and
//! directory steps: exFAT with 128 KiB clusters and FAT32, a root of hundreds
//! of long-named folders with `/.handos` made after them, 16 shards of tens
//! of index files, the sector cache cold.
//!
//! A lookup that has to search the root takes hundreds of reads. So removing
//! a build's scratch files must keep the path-walk cache, and the lookup runs
//! in stretches (`CardIo::find_index`) of a few reads each whatever the cache
//! holds.

use std::cell::Cell;
use std::path::PathBuf;
use std::process::Command;
use std::task::Poll;

use hand_index::card::{CardIo, Handles, INDEX_DIR, Lookup, Mode, Place};
use hand_index::{Builder, FileName, Index, LetterTable, Locator, Progress, Row, SortBy, Spec};
use orpheus_fs::host::{RamDisk, block_on};
use orpheus_fs::{CacheSlot, DirCursor, DirEntry, MountOptions, OpenMode, PathWalk, Volume, WalkCache};

type Vol<'c> = Volume<'c, RamDisk>;
type Io<'a, 'v, 'c> = CardIo<'a, 'v, 'c, RamDisk>;

const SPEC: Spec = Spec { sort: SortBy::Name, show_hidden: false, audio_only: false, images_only: false };
const ROW0: Row = Row {
    loc: Locator { dir: 0, index: 0 },
    size: 0,
    mtime: 0,
    letter: None,
    kind: hand_index::EntryKind::Other,
    hidden: false,
};
/// Entry sets in one stretch.
const FIND_SETS: u32 = 16;

fn have(tool: &str) -> bool {
    Command::new("sh").arg("-c").arg(format!("command -v {tool}")).output().is_ok_and(|o| o.status.success())
}

/// A formatted image: exFAT with 128 KiB clusters, or
/// FAT32 with 512-byte clusters (one FAT sector per directory cluster
/// crossed: the slowest FAT layout).
fn image(exfat: bool) -> Option<RamDisk> {
    let tool = if exfat { "mkfs.exfat" } else { "mkfs.fat" };
    if !have(tool) {
        panic!("this test needs {tool}");
    }
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("hand-index-piece");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(format!("{}-{:?}.img", if exfat { "exfat" } else { "fat32" }, std::thread::current().id()));
    let f = std::fs::File::create(&p).unwrap();
    f.set_len(if exfat { 192 << 20 } else { 64 << 20 }).unwrap();
    drop(f);
    let mut c = Command::new(tool);
    if exfat {
        c.args(["-q", "-c", "131072"]);
    } else {
        c.args(["-F", "32", "-s", "1"]);
    }
    assert!(c.arg(&p).output().unwrap().status.success());
    let d = RamDisk::from_bytes(std::fs::read(&p).unwrap());
    let _ = std::fs::remove_file(&p);
    Some(d)
}

fn mount<'c>(disk: RamDisk, cache: &'c mut [CacheSlot], walks: &'c mut WalkCache) -> Vol<'c> {
    let opts = MountOptions { read_only: false, write_prefix: None, partition: None };
    let mut v = block_on(Volume::mount(disk, cache, opts)).expect("mount");
    v.set_walk_cache(walks);
    v
}

fn track(i: usize) -> String {
    format!("/Album/{i:03} - Track Title Number {i}.mp3")
}

/// The card: `roots` artist folders in the root, `/Album` (`tracks`
/// files), `/.handos` after them, `per_shard` other index files in each
/// shard (half before the album's index, half after), art and library
/// files. Returns the disk and the album's index.
fn card(exfat: bool, roots: usize, tracks: usize, per_shard: usize) -> Option<(RamDisk, Index)> {
    let disk = image(exfat)?;
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let mut walks = WalkCache::EMPTY;
    let mut vol = mount(disk, &mut cache, &mut walks);
    block_on(async {
        for i in 0..roots {
            vol.create_dir(&format!("/{i:03} Some Artist Name With A Longer Title")).await.unwrap();
        }
        vol.create_dir("/Album").await.unwrap();
        for i in 0..tracks {
            let f = vol.open(&track(i), OpenMode::CreateNew).await.unwrap();
            vol.close(f).await.unwrap();
        }
        for d in ["/.handos", "/.handos/index", "/.handos/cache", "/.handos/cache/art", "/.handos/library"] {
            vol.create_dir(d).await.unwrap();
        }
        for s in 0..16u32 {
            vol.create_dir(&format!("{INDEX_DIR}/{s:x}")).await.unwrap();
        }
        other_index_files(&mut vol, 0..per_shard as u32 / 2).await;
        for p in ["/.handos/cache/art/A0000001", "/.handos/library/lib-a.ydb"] {
            let mut f = vol.open(p, OpenMode::CreateNew).await.unwrap();
            vol.write(&mut f, &[7u8; 2048]).await.unwrap();
            vol.close(f).await.unwrap();
        }
    });
    let ix = build(&mut vol);
    assert_eq!(ix.count() as usize, tracks);
    block_on(other_index_files(&mut vol, per_shard as u32 / 2..per_shard as u32));
    let (d, r) = block_on(vol.unmount());
    r.unwrap();
    Some((d, ix))
}

async fn other_index_files(vol: &mut Vol<'_>, ks: std::ops::Range<u32>) {
    for s in 0..16u32 {
        for k in ks.clone() {
            let name = FileName::index(0x1000 + k * 16 + s, SPEC);
            let f = vol.open(&format!("{INDEX_DIR}/{s:x}/{}", name.as_str()), OpenMode::CreateNew).await;
            vol.close(f.unwrap()).await.unwrap();
        }
    }
}

fn album(vol: &mut Vol<'_>) -> DirCursor {
    block_on(vol.open_dir("/Album")).unwrap()
}

/// The album's index built (or rebuilt in place) in one writing session:
/// it removes its scratch files at the end, as every build does.
fn build(vol: &mut Vol<'_>) -> Index {
    let start = album(vol);
    let mut scratch = vec![0u8; 8192];
    let mut h = Handles::new();
    let mut e = DirEntry::new();
    let mut cur = start;
    block_on(std::future::poll_fn(|cx| {
        let io = CardIo::new(vol, cx, &mut h, Mode::Write { alt: false });
        let mut b = Builder::new(&mut scratch, start.dir_cluster(), SPEC, 0).unwrap();
        let mut src = io.dir(start, &mut cur, &mut e);
        let ix = loop {
            if let Progress::Done(ix) = b.step(&mut io.store(), &mut src, 256).unwrap() {
                break ix;
            }
        };
        io.close_all().unwrap();
        Poll::Ready(ix)
    }))
}

/// Card operations: sector reads and directory slots stepped through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Ops {
    reads: u64,
    steps: u32,
}

impl std::fmt::Display for Ops {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:3} r {:5} s", self.reads, self.steps)
    }
}

fn ops(vol: &mut Vol<'_>) -> Ops {
    let steps = vol.dir_steps();
    Ops { reads: vol.device().reads, steps }
}

fn io_ops(io: &Io<'_, '_, '_>) -> Ops {
    io.with_vol(|v, _| ops(v))
}

fn since(a: Ops, b: Ops) -> Ops {
    Ops { reads: b.reads - a.reads, steps: b.steps - a.steps }
}

fn max(a: Ops, b: Ops) -> Ops {
    Ops { reads: a.reads.max(b.reads), steps: a.steps.max(b.steps) }
}

/// A firmware-style read-only session (`media::with_index`).
fn session<R>(vol: &mut Vol<'_>, f: FileName, at: &mut Option<Place>, g: impl FnOnce(&Io<'_, '_, '_>) -> R) -> R {
    let mut h = Handles::new();
    let mut g = Some(g);
    let kept = *at;
    let (r, p) = block_on(std::future::poll_fn(|cx| {
        let io = CardIo::new(vol, cx, &mut h, Mode::Read);
        if let Some(k) = kept {
            io.reuse(&f, k);
        }
        let r = (g.take().unwrap())(&io);
        let p = io.place(&f);
        io.close_all().unwrap();
        Poll::Ready((r, p))
    }));
    assert!(h.is_empty());
    *at = p;
    r
}

/// The caches as they usually are: `/.handos/index`
/// warmed at mount (`Volume::warm_walk`), then the art and library walks;
/// the sector cache cold.
fn caches_warm(vol: &mut Vol<'_>) {
    block_on(vol.warm_walk(INDEX_DIR)).unwrap();
    for p in ["/.handos/cache/art/A0000001", "/.handos/library/lib-a.ydb"] {
        let f = block_on(vol.open(p, OpenMode::Read)).unwrap();
        block_on(vol.close(f)).unwrap();
    }
    vol.invalidate_cached(0, u32::MAX);
}

/// The walk cache lost (a directory removed or renamed, a remount).
fn cache_lost(vol: &mut Vol<'_>) {
    vol.set_walk_cache(Box::leak(Box::new(WalkCache::EMPTY)));
    vol.invalidate_cached(0, u32::MAX);
}

/// The whole lookup with no budget (idle, paused): the outcome, its card
/// operations and the most between two asks of `left` (one stretch, or
/// the open with the header read).
fn lookup(vol: &mut Vol<'_>, dircl: u32, at: &mut Option<Place>) -> (Lookup, Ops, Ops) {
    let f = FileName::index(dircl, SPEC);
    let t0 = ops(vol);
    let mut gap = Ops::default();
    let r = session(vol, f, at, |io| {
        let last = Cell::new(io_ops(io));
        let gap_ = Cell::new(Ops::default());
        let mut w = PathWalk::START;
        let r = io
            .find_index(dircl, SPEC, &mut w, FIND_SETS, || {
                let now = io_ops(io);
                gap_.set(max(gap_.get(), since(last.get(), now)));
                last.set(now);
                true
            })
            .unwrap();
        gap = max(gap_.get(), since(last.get(), io_ops(io)));
        r
    });
    (r, since(t0, ops(vol)), gap)
}

/// The first rows of the window and the letter table, in one session
/// from the place.
fn first_rows(vol: &mut Vol<'_>, ix: &Index, at: &mut Option<Place>) {
    let mut e = DirEntry::new();
    session(vol, ix.file(), at, |io| {
        let mut rows = [ROW0; 4];
        for k in 0..2 {
            assert_eq!(ix.rows(&mut io.store(), 4 * k, &mut rows).unwrap(), 4);
            for r in &rows {
                io.with_vol(|v, cx| hand_index::card::spin(cx, v.open_locator(r.loc, &mut e))).unwrap();
            }
        }
        let mut t = LetterTable::<80>::EMPTY;
        t.load(ix, &mut io.store()).unwrap();
    });
}

/// The lookup of a listing's index on such a card does no root
/// search after an index build (which removes its scratch files) and no
/// stretch of it reads more than a few sectors, and the first listing's
/// index part (lookup, first rows, letter table) stays a few dozen sector
/// reads.
#[test]
fn regress_index_lookup_card_operations() {
    for exfat in [true, false] {
        let Some((disk, ix)) = card(exfat, 300, 300, 40) else { continue };
        let mut cache = vec![CacheSlot::EMPTY; 8];
        let mut walks = WalkCache::EMPTY;
        let mut vol = mount(disk, &mut cache, &mut walks);
        let dircl = album(&mut vol).dir_cluster();
        let fs = if exfat { "exFAT" } else { "FAT32" };
        caches_warm(&mut vol);
        for round in 0..3 {
            // A build while idle (the folder changed), then a listing.
            let _ = build(&mut vol);
            vol.invalidate_cached(0, u32::MAX);
            let mut at = None;
            let (r, all, gap) = lookup(&mut vol, dircl, &mut at);
            assert_eq!(r, Lookup::Found(ix), "{fs} round {round}");
            assert!(all.reads <= 12 && all.steps <= 200, "{fs} round {round}: lookup {all}");
            // FAT32 with 512-byte clusters: a FAT sector per directory cluster.
            let most = if exfat { 4 } else { 6 };
            assert!(gap.reads <= most && gap.steps <= 60, "{fs} round {round}: one stretch {gap}");
            let t = ops(&mut vol);
            first_rows(&mut vol, &ix, &mut at);
            let rows = since(t, ops(&mut vol));
            assert!(all.reads + rows.reads <= 30, "{fs} round {round}: first listing {all} + {rows}");
        }
        // The walk cache lost: the root is searched, but in stretches of a
        // few sectors each.
        cache_lost(&mut vol);
        let (r, all, gap) = lookup(&mut vol, dircl, &mut None);
        assert_eq!(r, Lookup::Found(ix));
        assert!(all.reads > 50, "{fs}: {all}: the root searched");
        assert!(gap.reads <= 6 && gap.steps <= 100, "{fs}: one stretch {gap}");
    }
}
