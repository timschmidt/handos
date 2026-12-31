# hand-fs

Allocation-free, async FAT12/16/32 and exFAT, taken from Orpheus; `rename` and the choice of folder slots are new
(see `docs/VENDORED.md`).

`#![no_std]`, no `alloc`, `#![forbid(unsafe_code)]`, no recursion, no
dependencies. Malformed media produce `Error::Corrupt` (or another error),
never a panic (fuzzed, see below). Host helpers live behind the `std`
feature.

## Decision: own crate, no third-party file system

Evaluated against these criteria (async without allocation, exFAT,
extent access, bounded RAM ≤ 8 KiB cache + ≤ 256 B per open file, write
support, licence MIT/Apache):

| Candidate | Result |
|---|---|
| `embedded-fatfs` (MIT, git-only; crates.io has a 0.0.0 placeholder) | FAT only, no exFAT; byte-stream I/O through `embedded-io-async` adapters rather than direct multi-sector transfers into the caller's buffer; no extent API; no resumable directory cursor that survives across UI frames (not verified). Would still need a second crate for exFAT. |
| `exfat-slim` 0.7.0 (Apache-2.0, read 2026-11-23) | exFAT only. Its up-case table is the first 128 code points (ASCII-only case folding); no MBR handling (the boot sector must be at LBA 0); no extent API; no resumable cursor; three separate `N`-slot caches (bitmap, FAT, data) plus a per-file `heapless::Vec` of touched sectors; README TODO: zero-fill past the valid-data length. |
| `block-device-driver` 0.2 (MIT) | Only a trait. Its `Aligned<A, [u8; SIZE]>` buffers cannot be produced from the stream ring / USB buffers without `unsafe` or a copy. |
| `embedded-sdmmc` | Synchronous, FAT16/32 only. |

Two crates (FAT + exFAT) would also mean two caches, two directory
iterators, two long-name implementations and two code bases in the image. `hand-fs` shares the cache, the directory walker, the name matching
and the allocation logic between FAT and exFAT (about 3 300 lines without
tests, tables and host helpers). An adapter from `block-device-driver::BlockDevice` to
`hand_fs::BlockDevice` is a few
lines if the SD driver ends up speaking that trait.

## API

```rust
pub trait BlockDevice {                    // 512-byte sectors, absolute LBAs
    type Error;
    async fn read(&mut self, lba: u32, buf: &mut [[u8; 512]]) -> Result<(), Self::Error>;
    async fn write(&mut self, lba: u32, buf: &[[u8; 512]]) -> Result<(), Self::Error>;
    async fn sync(&mut self) -> Result<(), Self::Error> { Ok(()) }   // card busy done
    fn sector_count(&self) -> u32;
}
```

* One call = one multi-block transfer (CMD18/CMD25). File data goes straight
  between the device and the caller's buffer whenever the request covers
  whole sectors of a contiguous cluster run; only partial sectors and
  metadata use the cache. Buffers carry no alignment guarantee (bounce in the
  driver if DMA needs it). `&mut T` implements the trait too.
* `Volume::mount(dev, &mut [CacheSlot], MountOptions { read_only, write_prefix, partition })`
  finds an MBR partition (types 01/04/06/07/0B/0C/0E, or the given index) or
  a boot sector at LBA 0 ("superfloppy"); GPT → `Unsupported`.
* A chain that goes in a circle is `Corrupt`, found within some four times its
  length and with one number of state (Brent). The volume keeps four places on
  long chains, so that a jump far into a file is not walked from the start
  again. Only files opened since the last removal or cut leave and use them.
* A chain need not be a circle to be long: a file of 4 GB on 512-byte clusters
  has 8 million links, and a file can be made so that each of them is in
  another sector of the table. Whoever shares the card uses `reach`,
  `read_step`, `read_dir_step` and `free_bytes_step`. They say `Error::Again`
  after some 60 sectors, with what was done kept; ask the same again, after
  others had the volume. No other call ever says it. A way that takes more
  than 131 072 sectors of the table is `Corrupt`; 4 GB in one piece on the
  smallest clusters take half of that.
* A `File` that is open while it is removed or cut elsewhere, or of another
  mount, is of no use: its clusters may be another file's.
* Files are plain values (`File`, 64 bytes) and directory cursors
  (`DirCursor`, 48 bytes) do not borrow the volume: put the `Volume` in an
  `embassy_sync::mutex::Mutex` and lock it per call.

| Call | Notes |
|---|---|
| `open(path, OpenMode::{Read, ReadWrite, Create, CreateNew, Truncate})` | Case-insensitive path walk; `.` ignored, `..` refused |
| `read`, `read_exact_or_eof`, `write`, `File::seek/set_position` | Seek is free (no I/O); writing past the end zero-fills the gap |
| `reach(&mut File)` | Goes to the position, so that the next read or write there need not; in steps |
| `read_step`, `read_dir_step`, `free_bytes_step` | As `read_exact_or_eof`, `read_dir` and `free_bytes`, in steps. `read_dir_step` ends one after 960 slots without an entry |
| `set_len` | FAT: zero-fills; exFAT: allocates only (valid-data length unchanged, reads as zeros) |
| `mark_valid` | exFAT: valid length := size (raw-LBA scratch files) |
| `rewrite(&mut File, data) -> bool` | Whole content replaced inside the file's own clusters when they are as many as `data` needs: nothing freed or allocated, no data sector read; `false` (untouched) otherwise |
| `write_entry` + `flush_step` | `close` in steps: the entry into the cache, then one dirty sector (or the sync and clean flag) per call |
| `find_free_step(sectors)` | The allocation search in stretches of at most `sectors` FAT/bitmap sectors: the next-free hint moves to a free cluster |
| `flush_file` / `close` | Writes the entry (size, first cluster, time, exFAT checksum), then `flush()` — fsync semantics |
| `flush` | All dirty sectors, FSINFO, clears the volume dirty flag, `sync()` |
| `create_dir`, `remove` (file or empty dir), `rename` (also moves; replaces an existing file) | |
| `remove_tree(path, buf, &mut DirEntry)` | A folder with all that is in it. On a damaged card a folder's entry can lead to one of the owner's: `Corrupt`, and nothing in it is touched, unless each folder has one entry only and on FAT its `..` is right. Reads all folders of the card, once for a path after mounting and once for each folder below |
| `open_dir`, `root`, `read_dir(&mut cursor, &mut DirEntry) -> bool`, `seek_dir(cursor, index)`, `dir_cursor(&entry)` | Iteration from disk, cursor is `Copy` and resumable |
| `stat`, `exists`, `open_entry(&DirEntry)` (read-only) | |
| `DirEntry::locator()` / `open_locator` | `(dir first cluster, entry index)`: opens a file again without a path walk |
| `extents(&File)` + `next_extent` → `Extent { lba, sectors, offset }`, `is_contiguous` | Absolute device LBAs; last run cut to the file size |
| `free_clusters`, `free_bytes`, `kind`, `cluster_size`, `serial`, `set_time`, `cache_stats`, `dirty_sectors`, `device()` + `invalidate_cached` (raw-LBA work), `unmount() -> (D, Result)` | |

Names: long names on FAT (UTF-16, with 8.3 aliases `NAME~N` / `NAHHHH~N` and
Windows NT lower-case flags for all-lower-case 8.3 names), exFAT names with
name hash from the volume's up-case table. `DirEntry::name()` is UTF-8 (up to
765 bytes). Lookup uses Unicode simple case folding (CaseFolding status C+S,
whole BMP: Latin, Greek, Cyrillic, Armenian, Georgian, Cherokee, ...);
`unicode::fold`/`eq_ignore_case` are public for sorting names.
Tables are generated by `tools/gen_tables.py` (Unicode 17 data; the exFAT
recommended up-case table read back from `mkfs.exfat` and checked against
its checksum 0xE619D30D). Regenerate with
`python3 tools/gen_tables.py > src/tables.rs && cargo fmt`.

### Write prefix

`MountOptions::write_prefix = Some("/.handos")`: every mutating path call
(`open` for writing, `create_dir`, `remove`, `rename` both ends) must lie at
or below the prefix (component-wise, case-insensitive) or fails with
`OutsidePrefix`; `..` is refused everywhere. Handles from `open_entry` are
read-only. Raw-LBA writes through `device()` are outside this check.

## Write ordering and power cuts

* Cache write-back order: allocation (FAT/bitmap) and data sectors before any
  directory sector, lowest LBA first; FAT copies are written together.
* Allocation: cluster marked used → data written → directory entry updated.
  Freeing (truncate, delete): entry written and flushed → clusters freed.
  The next-free hint then points at the freed chain's first cluster (the
  next allocation takes it without a search; FAT32 keeps the hint in
  FSINFO, exFAT only in RAM, so the first search after mounting starts at
  cluster 2 unless `find_free_step` or a free moved it).
* `rewrite`: data sectors (whole ones at once, the partial last one through
  the cache) before the entry; a cut leaves the old file, the new one, or
  new data under the old entry (its length), never a volume needing repair
  (`tests/rewrite.rs`, a cut after every write on FAT16, FAT32 and exFAT).
* `rename` writes the new entry before it removes the old one, and first
  notes in the hidden file `/.handos/rename.jnl` what it is about to do. A cut
  leaves the file under the old name, the new name or both; the next writable
  mount of a volume still marked as in use finishes the move or takes it back
  (`src/rename.rs`; `tests/rename_cut.rs` cuts at every write of the move and
  of its repair). The first rename on a card makes that file.
* An exFAT set never starts in the last slot of a sector, so its length and
  its checksum change in one write. For folders that other programs made
  otherwise, `rename` notes the growth in the same record.
* A folder's new cluster is marked as its last before the old last one points
  to it.
* New FAT directories: `.`/`..` reach the medium before the parent entry.
* Dirty flag: FAT16/32 `FAT[1]` clean bit, exFAT `VolumeFlags.VolumeDirty`,
  set (written through) at the first change, cleared by `flush`.

What a cut can leave (verified by `tests/powercut.rs`, about 260 cut
points over FAT12/16/32/exFAT, torn multi-sector writes included): the volume
always mounts and walks, no two files share a cluster, and `fsck -n` reports
only leak-class findings: lost clusters, a chain longer than the file size
("truncating"), wrong free count, FAT copies differing, orphaned long-name
entries, and on exFAT "more clusters are allocated" for a FAT-chained
directory that grew.

## RAM

Measured on the host (`cargo test -p hand-fs -- --nocapture ram`; pointers
are 8 bytes here, 4 on the device, so device figures are at most these):

| Item | Bytes |
|---|---|
| `Volume` state without the device and the cache slots | 304 |
| `WalkCache` (3 directories, lent with `set_walk_cache`) | 140 |
| `CacheSlot` (one sector + tag); minimum 2 slots, 8 planned (4 160 B) | 520 |
| `File` (position, sizes, entry location, one-run extent cache) | 64 |
| `DirCursor` | 48 |
| `DirEntry` (name buffer 768 B + metadata) | 888 |
| Futures: `read` 552, `write` 704, `read_dir` 792, `flush` 352, `set_len` 712, `open` 1 512, `create_dir` 1 624, `remove` 1 144, `rename` 2 912, `mount` 2 800 | (in the calling task's future) |

No static data except read-only tables (case-fold and up-case runs, 317 of
them, about 2.5 KiB; CP437, 256 B) and one 512-byte zero sector.

## Tests

`cargo test -p hand-fs` needs nothing but Rust: it makes its own images. With
`--features tools` (`cargo xtask gate`) images come from `mkfs.fat` and
`mkfs.exfat`, `fsck -n` looks at every result and mtools reads the files back;
a missing program is then a failure. Images are in memory, or sparse in a
folder under `target/tmp` that goes when the test ends.

`HANDOS_FS_AGAIN=10` lets the first ten calls in steps after each mount say
`Error::Again` for no reason, and `HANDOS_FS_AGAIN=random` about every other
one. The tests of all crates that use a volume have to pass like that, too.

| Test | What |
|---|---|
| unit (`src/`) | Case folding against `CaseFolding.txt`, up-case, CP437, in-place UTF-16→UTF-8, 8.3 forms and aliases, name validation, RAM figures |
| `write_ops` | FAT12 (s1, s8), FAT16 (s1, s8), FAT32 (s1, s8), exFAT (512 B, 4 KiB, 32 KiB clusters): mkdir, files of edge sizes written in random chunks, overwrite, write past end, truncate/extend, open modes, case-insensitive lookup, renames (same dir, cross dir, case only, over a file, a directory), deletes, free-count check after remount, read back against a model, mtools reads every FAT file identically, `dump.exfat` lists exFAT names |
| `bigdir` | 2 500 long Unicode names on FAT16, FAT32, exFAT: list in 37-entry windows from stored cursors, `seek_dir`, locator round trip, case-insensitive lookups, delete half |
| `large_file` | exFAT file of 4.3 GiB (sparse image), reads across the 4 GiB boundary, one extent, allocate-only extension to 5 GiB; FAT32 refuses ≥ 4 GiB |
| `linux_images` | Files and directories written by mtools (Unicode, 8.3, lower-case 8.3, mixed case) on FAT12/16/32 read back byte-exact; a file fragmented by mtools mapped through `extents` and read raw; read-only mount leaves the image bit-identical |
| `extents` | Interleaved appends fragment two files (FAT16/32, exFAT incl. NoFatChain→FAT-chain conversion); raw extent reads equal file reads; contiguous scratch file written through raw LBAs |
| `powercut`, `rename_cut` | See above |
| `mount_options` | MBR with two partitions (partition selection, bytes outside partitions untouched), GPT refused, blank media, write prefix, path rules, fixed FAT16 root full, non-standard exFAT up-case table (name hash checked against `dump.exfat`), 2-slot cache |
| `fuzz_smoke` | Stable-toolchain run of the fuzz harness: directed hostile cluster numbers/sizes in every directory entry, then 3 000 random mutations (`HANDOS_FS_FUZZ_ITERS` to change); replays `fuzz/regress/*` |
| `chains` | Chains in circles, long ones, scattered ones and random ones, folders of deleted entries, on volumes up to 512 GB whose table is made up while it is read: files, folders, removal; counted in links and sectors. `crafted::run` is the same for hand-soak |
| `handles` | Files that stay open while others are written, removed, cut and replaced and get each other's clusters, against a model (`HANDLES_SEEDS` for more rounds) |
| `costs` | Sectors read for listing 1000 files and for 10 MB forward, backward and from the end |
| `ram_figures` | Future sizes |

exFAT files created by Linux could not be tested: exfatprogs has no copy
tool, no FUSE exFAT driver is installed, and loop mounts need root. exFAT is
covered by our own round trips, `fsck.exfat` and `dump.exfat`.

### Fuzzing

```
cd crates/hand-fs && cargo +nightly fuzz run mount_walk -- -max_len=4096
```

The input picks one of four seed images (FAT12 128 KiB, FAT16 4 MiB, FAT32
33 MiB, exFAT 3 MiB, each with nested directories, long names and fragmented
files) and patches bytes in its first 16 MiB; the harness mounts (read-only
or read-write), walks and reads everything, performs a few writes, flushes,
remounts and walks again. Crashes go to `fuzz/regress/` once fixed.

## Not supported / known limits

* Logical sector size other than 512; GPT; exFAT with two FATs (TexFAT) is
  mounted read-only.
* Volume label not exposed.
* Open handles are not tracked: removing or renaming a file that is open
  leaves a stale handle (callers own that rule).
* A `File` keeps one cached extent run; a fragmented file walks the FAT once
  per fragment on sequential reads (re-walks from the start on backward
  seeks before the cached run).
* 8.3 alias generation tries 8 candidates per name; a directory where all
  are taken returns `DirectoryFull`.
* Case folding: BMP only (supplementary-plane letters compare exactly).
* A non-standard exFAT up-case table is supported but slow (the table is
  scanned per non-ASCII character when hashing a new name).
* exFAT `PercentInUse` is not updated (fsck does not mind); UTC offsets are
  written as "unspecified".
* Indexing panic sites exist where bounds hold by construction; no fuzz run
  has reached one, but there is no static proof.
* Not measured yet: code size in the firmware image, speed on the device.
