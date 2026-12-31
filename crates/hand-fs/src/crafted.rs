//! Cards whose allocation table is made up while it is read, so that a chain can be as long and as wrong as a test
//! wants, on a volume of any size (feature `std`).

use std::boxed::Box;
use std::sync::LazyLock;
use std::vec::Vec;

use crate::host::{HostError, SparseDisk, blank, block_on};
use crate::{BlockDevice, CacheSlot, DirEntry, Error, FsKind, MountOptions, OpenMode, Sector, Volume};

/// What the table says about a cluster, if it is not what is on the disk.
pub type Link = Box<dyn Fn(u32) -> Option<u32>>;
/// The end of a chain, whatever the volume.
pub const END: u32 = 0x0FFF_FFFF;

/// The device.
pub struct Crafted {
    /// What was written, and what the table says where `link` says nothing.
    pub disk: SparseDisk,
    fat: u32,
    fat_len: u32,
    /// Asked for each link that is read.
    pub link: Link,
    /// Sectors read.
    pub reads: u64,
}

impl BlockDevice for Crafted {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        self.reads += buf.len() as u64;
        self.disk.read(lba, buf).await?;
        for (s, at) in buf.iter_mut().zip(lba..) {
            let Some(k) = at.checked_sub(self.fat).filter(|k| *k < self.fat_len) else { continue };
            for (e, c) in s.as_chunks_mut::<4>().0.iter_mut().zip(k * 128..) {
                if let Some(to) = (self.link)(c) {
                    // The end is another number on exFAT.
                    *e = if to == END { u32::MAX } else { to }.to_le_bytes();
                }
            }
        }
        Ok(())
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        self.disk.write(lba, buf).await
    }
    fn sector_count(&self) -> u32 {
        self.disk.sector_count()
    }
}

/// A volume with the file `/LONG.BIN` and the folder `/LONG`, which begin at `first` and are to have `size` bytes; the
/// folder is empty until somebody writes to its sectors.
///
/// # Panics
/// If there is no such volume.
#[must_use]
pub fn craft(kind: FsKind, cluster: u32, sectors: u32, first: u32, size: u64, link: Link) -> Crafted {
    let mut disk = blank(kind, cluster, sectors);
    let mut slots = std::vec![CacheSlot::EMPTY; 4];
    let mut vol = block_on(Volume::mount(&mut disk, &mut slots, MountOptions::default())).unwrap();
    block_on(async {
        vol.create_dir("/LONG").await.unwrap();
        let mut f = vol.open("/LONG.BIN", OpenMode::CreateNew).await.unwrap();
        vol.write(&mut f, &[1]).await.unwrap();
        vol.close(f).await.unwrap();
        vol.flush().await.unwrap();
    });
    let head = disk.sector(0);
    let at = |o: usize| u32::from_le_bytes(head[o..o + 4].try_into().unwrap());
    let (fat, fat_len, data, root) = if kind == FsKind::ExFat {
        (at(80), at(84), at(88), at(96))
    } else {
        let reserved = u32::from(u16::from_le_bytes([head[14], head[15]]));
        (reserved, at(36), reserved + 2 * at(36), at(44))
    };
    let lba = data + (root - 2) * cluster;
    for lba in lba..lba + cluster {
        let mut s = disk.sector(lba);
        for i in 0..16 {
            let e = &mut s[i * 32..];
            if kind == FsKind::ExFat && e[0] == 0x85 {
                let e = &mut e[..32 * 3];
                e[33] = 1;
                e[40..48].copy_from_slice(&size.to_le_bytes());
                e[52..56].copy_from_slice(&first.to_le_bytes());
                e[56..64].copy_from_slice(&size.to_le_bytes());
                let bytes = e.iter().enumerate().filter(|(i, _)| !matches!(i, 2 | 3));
                let sum = bytes.fold(0u16, |sum, (_, b)| sum.rotate_right(1).wrapping_add((*b).into()));
                e[2..4].copy_from_slice(&sum.to_le_bytes());
            } else if kind != FsKind::ExFat && e[..4] == *b"LONG" {
                e[20..22].copy_from_slice(&(first >> 16).to_le_bytes()[..2]);
                e[26..28].copy_from_slice(&first.to_le_bytes()[..2]);
                if e[11] & 0x10 == 0 {
                    e[28..32].copy_from_slice(&u32::try_from(size).unwrap().to_le_bytes());
                }
            }
        }
        disk.set_sector(lba, &s);
    }
    Crafted { disk: disk.freeze(), fat, fat_len, link, reads: 0 }
}

/// Where the chains of [`run`] begin: behind the bitmap.
const FIRST: u32 = 20_000;

/// A case for the fuzzers: the first byte chooses the volume, each of the others says where a cluster leads to. Goes
/// along the chain in every way there is, which may fail but must not take more steps than there are clusters.
///
/// # Panics
/// If it takes more.
pub fn run(data: &[u8]) {
    static BASES: LazyLock<Vec<(SparseDisk, u32, u32)>> = LazyLock::new(|| {
        let make = |(kind, cluster, size)| {
            let c = craft(kind, cluster, 1 << 24, FIRST, size, Box::new(|_| None));
            (c.disk, c.fat, c.fat_len)
        };
        let most = u64::from(u32::MAX);
        [(FsKind::Fat32, 1, most), (FsKind::Fat32, 64, most), (FsKind::ExFat, 1, 1 << 28), (FsKind::ExFat, 64, most)]
            .map(make)
            .into()
    });
    let Some((choice, links)) = data.split_first() else { return };
    let links: Vec<u8> = links.iter().take(250).copied().collect();
    // One after the other in the table, or each in a sector of its own.
    let (n, far) = (links.len() as u32, if choice & 4 == 0 { 1 } else { 130 });
    let link = move |c: u32| {
        let k = c.checked_sub(FIRST)?;
        let to = u32::from(*links.get((k / far) as usize).filter(|_| k % far == 0)?);
        Some(if to == 255 { END } else { FIRST + to * far })
    };
    let (disk, fat, fat_len) = BASES[usize::from(choice & 3)].clone();
    let card = Crafted { disk, fat, fat_len, link: Box::new(link), reads: 0 };
    let mut slots = std::vec![CacheSlot::EMPTY; 4];
    let mut vol = block_on(Volume::mount(card, &mut slots, MountOptions::default())).expect("the volume is sound");
    let mut before = vol.link_steps();
    let mut most = |vol: &Volume<'_, Crafted>, times: u32, what: &str| {
        let links = vol.link_steps() - before;
        before += links;
        assert!(links <= u64::from(times * (n + 50)), "{what}: {links} links, but there are {n}");
    };
    block_on(async {
        let mut b = [0; 100];
        let mut f = vol.open("/LONG.BIN", OpenMode::ReadWrite).await.expect("it is there");
        for at in [f.size() - 100, 0, f.size() / 2] {
            f.set_position(at);
            let _ = vol.read(&mut f, &mut b).await;
            most(&vol, 4, "a jump");
        }
        let mut runs = vol.extents(&f);
        while let Ok(Some(_)) = vol.next_extent(&mut runs).await {}
        most(&vol, 4, "all runs");
        f.set_position(0);
        while let Ok(1..) = vol.read(&mut f, &mut b).await {
            f.set_position(f.position() - 100 + u64::from(vol.cluster_size()));
        }
        // The run ahead is looked at again after each step back.
        most(&vol, 12, "from start to end");
        let mut e = DirEntry::new();
        let mut at = vol.open_dir("/LONG").await.expect("it is there");
        let _ = vol.seek_dir(&mut at, 60_000).await;
        most(&vol, 4, "a jump in the folder");
        let _ = vol.set_len(&mut f, u64::from(vol.cluster_size()) * u64::from(n / 2)).await;
        let _ = vol.remove("/LONG.BIN").await;
        most(&vol, 12, "making it shorter and removing it");
        let _ = vol.open("/LONG/x", OpenMode::Create).await;
        let _ = vol.read_dir(&mut at, &mut e).await;
        assert!(!matches!(vol.flush().await, Err(Error::Io(_))));
    });
}
