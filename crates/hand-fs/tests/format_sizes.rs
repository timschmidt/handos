//! `hand_fs::format` on cards of every size that is sold, as sparse images,
//! and with the card pulled out at every write.

use hand_fs::format::format;
use hand_fs::host::{HostError, SparseDisk, blank, block_on};
use hand_fs::{BlockDevice, CacheSlot, FsKind, MountOptions, OpenMode, Sector, Volume};

/// Where the partition of a new card begins, by its size in GB.
fn first(gb: u32) -> u32 {
    if gb > 32 { 32_768 } else { 8192 }
}

/// A card of so many GB (of 1000³ bytes, as they are sold) with a partition
/// table, and something of an old file system.
fn sold(gb: u32) -> SparseDisk {
    let sectors = (u64::from(gb) * 1_000_000_000 / 512) as u32;
    let mut d = SparseDisk::new(sectors);
    let start = first(gb);
    let mut s: Sector = [0; 512];
    s[446 + 4] = if gb > 32 { 0x07 } else { 0x0C };
    s[446 + 8..446 + 12].copy_from_slice(&start.to_le_bytes());
    s[446 + 12..446 + 16].copy_from_slice(&(sectors - start).to_le_bytes());
    s[510..].copy_from_slice(&[0x55, 0xAA]);
    d.set_sector(0, &s);
    for i in 0..3000 {
        d.set_sector(start + i * 7, &[0xA5; 512]);
    }
    d.freeze()
}

/// The partition alone, for programs that want an image of a file system.
#[cfg(feature = "tools")]
fn fsck(d: &SparseDisk, start: u32, kind: FsKind) {
    let part = d.part(start);
    hand_testkit::tools::fsck(kind == FsKind::ExFat, |path| part.save(path).unwrap());
}
#[cfg(not(feature = "tools"))]
fn fsck(_: &SparseDisk, _: u32, _: FsKind) {}

fn mounts(d: &mut impl BlockDevice) -> bool {
    let opts = MountOptions { read_only: true, ..MountOptions::default() };
    block_on(Volume::mount(d, &mut [CacheSlot::EMPTY; 4], opts)).is_ok()
}

/// It takes files, in a folder and beside it, and gives them back.
fn use_it(d: SparseDisk, kind: FsKind) -> SparseDisk {
    let mut cache = [CacheSlot::EMPTY; 8];
    let mut v = block_on(Volume::mount(d, &mut cache, MountOptions::default())).unwrap();
    assert_eq!(v.kind(), kind);
    block_on(async {
        v.create_dir("/Books").await.unwrap();
        for i in 0..20u8 {
            let mut f = v.open(&format!("/Books/{i}.txt"), OpenMode::CreateNew).await.unwrap();
            v.write(&mut f, &vec![i; 70_000]).await.unwrap();
            v.close(f).await.unwrap();
        }
        let mut f = v.open("/Books/7.txt", OpenMode::Read).await.unwrap();
        let mut b = vec![0; 80_000];
        assert_eq!(v.read_exact_or_eof(&mut f, &mut b).await.unwrap(), 70_000);
        assert!(b[..70_000].iter().all(|x| *x == 7));
        let (d, r) = v.unmount().await;
        r.unwrap();
        d
    })
}

#[test]
fn every_size_that_is_sold() {
    for gb in [1, 2, 4, 32, 64, 128, 512] {
        let mut d = sold(gb);
        let (table, start) = (d.sector(0), first(gb));
        let f = block_on(format(&mut d, None, 0x1234_ABCD, &mut [[0; 512]; 32])).unwrap();
        let kind = if gb > 32 { FsKind::ExFat } else { FsKind::Fat32 };
        assert_eq!((f.kind, f.start, f.sectors), (kind, start, d.sector_count() - start), "{gb} GB");
        // Nothing is wasted but what the tables and the borders take.
        let room = u64::from(f.clusters) * u64::from(f.cluster_bytes);
        assert!(room > u64::from(f.sectors) * 512 / 1000 * 985, "{gb} GB: {room}");
        assert_eq!(d.sector(0), table, "the partition table stays");
        fsck(&d, start, kind);
        let d = use_it(d, kind);
        fsck(&d, start, kind);
    }
}

/// Notes what is written, sector by sector.
struct Notes {
    inner: SparseDisk,
    all: Vec<(u32, Sector)>,
}

impl BlockDevice for Notes {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        self.inner.read(lba, buf).await
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        self.all.extend((lba..).zip(buf.iter().copied()));
        self.inner.write(lba, buf).await
    }
    fn sector_count(&self) -> u32 {
        self.inner.sector_count()
    }
}

/// The card is pulled out, or the power goes, after each sector: what is left
/// is no file system at all, and it can be formatted again.
#[test]
fn pulled_out_at_every_write() {
    let cards = [
        (sold(1), first(1), FsKind::Fat32),
        (sold(64), first(64), FsKind::ExFat),
        // Without a partition table, as some cameras make them.
        (blank(FsKind::Fat32, 8, 600 << 11).freeze(), 0, FsKind::Fat32),
    ];
    for (card, start, kind) in cards {
        let mut whole = Notes { inner: card.clone(), all: Vec::new() };
        block_on(format(&mut whole, None, 1, &mut [[0; 512]; 64])).unwrap();
        let all = whole.all.len();
        assert!(all > 1000, "{all}");
        let mut left = card;
        for (i, (lba, s)) in whole.all.iter().enumerate() {
            left.set_sector(*lba, s);
            assert_eq!(mounts(&mut left), i + 1 == all, "{kind:?} at {start}, {} of {all}", i + 1);
            // The same way again from here: the first, the last, some between.
            if i < 4 || i % (all / 12) == 0 || i + 6 > all {
                let mut again = left.clone();
                let f = block_on(format(&mut again, None, 1, &mut [[0; 512]; 64])).unwrap();
                assert_eq!((f.kind, f.start), (kind, start), "{i}");
                fsck(&use_it(again, kind), start, kind);
            }
        }
    }
}
