//! Damage with a purpose: one to four fields of a card's structures get hostile values, and then every checksum over
//! them is made right again, so that exFAT does not refuse them unseen. Whatever follows may fail, but must not panic,
//! must end, and must not touch a sector outside the volume.
//!
//! No clock, no threads and no files, so that it also runs where `usize` has 32 bits, as on the device: see
//! `examples/damage32.rs`.

use std::collections::HashMap;

use hand_fs::host::{HostError, OverlayDisk, block_on, fuzz_bases};
use hand_fs::{BlockDevice, CacheSlot, DirEntry, Error, File, MountOptions, OpenMode, PathWalk, SeekFrom, Volume};

type Sector = [u8; 512];

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }
}

fn get(b: &[u8], at: usize, n: usize) -> u64 {
    b[at..at + n].iter().rev().fold(0, |v, b| v << 8 | u64::from(*b))
}

/// An undamaged image and where its structures are. All have clusters of one sector.
pub struct Base {
    image: Vec<u8>,
    /// Bits of an entry in the FAT; exFAT has 32 too.
    bits: usize,
    exfat: bool,
    fat: usize,
    data: usize,
    clusters: u32,
    /// Clusters in use.
    used: Vec<u32>,
    /// FAT: each entry that is no long name. exFAT: the slots of each set, longer than it is.
    sets: Vec<Vec<usize>>,
    /// exFAT: the entries for bitmap and up-case table.
    system: Vec<usize>,
    record: Option<usize>,
}

impl Base {
    fn new(image: Vec<u8>) -> Base {
        let exfat = &image[3..8] == b"EXFAT";
        let head: Sector = image[..512].try_into().unwrap();
        let at = |o, n| get(&head, o, n) as usize;
        let (bits, fat, data, clusters) = if exfat {
            (32, at(80, 4), at(88, 4), at(92, 4))
        } else {
            let len = if at(22, 2) != 0 { at(22, 2) } else { at(36, 4) };
            let data = at(14, 2) + 2 * len + at(17, 2) / 16;
            let all = if at(19, 2) != 0 { at(19, 2) } else { at(32, 4) };
            let clusters = all - data;
            (
                if clusters < 4085 {
                    12
                } else if clusters < 65525 {
                    16
                } else {
                    32
                },
                at(14, 2),
                data,
                clusters,
            )
        };
        let mut b = Base {
            image,
            bits,
            exfat,
            fat: fat * 512,
            data: data * 512,
            clusters: clusters as u32,
            used: Vec::new(),
            sets: Vec::new(),
            system: Vec::new(),
            record: None,
        };
        b.used = (2..b.clusters + 2).filter(|&c| b.link(c) != 0 || b.sector(c).iter().any(|&x| x != 0)).collect();
        let roots = if exfat || bits == 32 { 0 } else { at(17, 2) * 32 };
        let clusters = b.used.iter().map(|c| b.data + (*c as usize - 2) * 512);
        let sectors: Vec<usize> = (b.data - roots..b.data).step_by(512).chain(clusters).collect();
        for s in sectors {
            if &b.image[s..s + 4] == b"HMV1" {
                b.record = Some(s);
                continue;
            }
            for slot in (s..s + 512).step_by(32) {
                let e = &b.image[slot..slot + 32];
                if !exfat && e[0] > b' ' && e[0] != 0xE5 && e[..11].iter().all(|c| *c >= b' ') && e[11] & 0xC8 == 0 {
                    b.sets.push(vec![slot]);
                } else if exfat && matches!(e[0], 0x81 | 0x82) && e[24..32] != [0; 8] {
                    b.system.push(slot);
                } else if exfat && e[0] == 0x85 && (2..19).contains(&e[1]) {
                    b.sets.extend(b.slots(slot));
                }
            }
        }
        assert!(b.sets.len() > 10 && (!exfat || b.system.len() == 2), "{} sets", b.sets.len());
        b
    }

    fn sector(&self, c: u32) -> &[u8] {
        &self.image[self.data + (c as usize - 2) * 512..][..512]
    }

    fn link(&self, c: u32) -> u32 {
        let c = c as usize;
        match self.bits {
            12 => (get(&self.image, self.fat + c * 3 / 2, 2) as u32 >> (c % 2 * 4)) & 0xFFF,
            16 => get(&self.image, self.fat + c * 2, 2) as u32,
            _ => get(&self.image, self.fat + c * 4, 4) as u32,
        }
    }

    /// The slots of an exFAT set, found by trying where the folder goes on until the checksum is right.
    fn slots(&self, first: usize) -> Option<Vec<usize>> {
        let count = usize::from(self.image[first + 1]) + 1;
        let place = |jump: Option<usize>| -> Vec<usize> {
            let edge = first / 512 * 512 + 512;
            let slots = (0..19).map(|k| first + 32 * k);
            slots.map(|s| if s < edge { s } else { jump.unwrap_or(edge) + (s - edge) }).collect()
        };
        let c = ((first - self.data) / 512) as u32 + 2;
        let chained = self.link(c).checked_sub(2).filter(|n| *n < self.clusters);
        [None, chained.map(|n| self.data + n as usize * 512)].into_iter().map(place).find(|slots| {
            slots.iter().all(|s| s + 32 <= self.image.len())
                && set_sum(slots[..count].iter().map(|s| self.image[*s..s + 32].try_into().unwrap()))
                    == get(&self.image, first + 2, 2) as u16
        })
    }
}

fn set_sum(slots: impl Iterator<Item = [u8; 32]>) -> u16 {
    let bytes = slots.enumerate().flat_map(|(k, s)| s.into_iter().enumerate().map(move |(i, b)| (k * 32 + i, b)));
    bytes.filter(|(i, _)| !matches!(i, 2 | 3)).fold(0, |sum: u16, (_, b)| sum.rotate_right(1).wrapping_add(b.into()))
}

fn sum32(bytes: impl Iterator<Item = u8>) -> u32 {
    bytes.fold(0, |sum: u32, b| sum.rotate_right(1).wrapping_add(b.into()))
}

/// The four images of the fuzzer, and each again with a move that a power cut stopped.
pub fn bases() -> Vec<Base> {
    fuzz_bases().into_iter().flat_map(|image| [Base::new(cut_move(&image)), Base::new(image)]).collect()
}

fn cut_move(image: &[u8]) -> Vec<u8> {
    for writes in 1.. {
        let mut disk = hand_fs::host::RamDisk::from_bytes(image.to_vec());
        let mut slots = vec![CacheSlot::EMPTY; 4];
        let faulty = hand_fs::host::FaultyDisk::new(&mut disk, None);
        let mut vol = block_on(Volume::mount(faulty, &mut slots, MountOptions::default())).unwrap();
        // The first makes the record's file.
        block_on(vol.rename("/README.TXT", "/Music/Read me first.txt")).unwrap();
        block_on(vol.flush()).unwrap();
        vol.device().writes_left = Some(writes);
        let done = block_on(vol.rename("/Music/Read me first.txt", "/frag b.bin")).is_ok();
        assert!(!done, "no cut left a record");
        let mut sectors = disk.data.chunks(512);
        if sectors.any(|s| &s[..4] == b"HMV1" && s[4] == 1) && writes > 3 {
            return disk.data;
        }
    }
    unreachable!()
}

/// The device: the volume somewhere on it, and nothing else that may be touched but sector 0.
pub struct Card<'a> {
    disk: OverlayDisk<'a>,
    start: u32,
    sectors: u32,
    /// Sectors read and written.
    pub work: u64,
}

/// Far more than the operations below can need on 34 MB.
const MOST: u64 = 6_000_000;

impl Card<'_> {
    fn within(&mut self, lba: u32, n: usize) -> u32 {
        self.work += n as u64;
        assert!(self.work < MOST, "there is no end to it");
        let from = lba.checked_sub(self.start).filter(|f| u64::from(*f) + n as u64 <= u64::from(self.sectors));
        from.unwrap_or_else(|| panic!("{n} sectors at {lba} are outside the volume at {}", self.start))
    }
}

impl BlockDevice for Card<'_> {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        if lba == 0 && buf.len() == 1 {
            buf[0] = [0; 512];
            buf[0][446 + 4] = 7;
            buf[0][446 + 8..446 + 12].copy_from_slice(&self.start.to_le_bytes());
            buf[0][446 + 12..446 + 16].copy_from_slice(&self.sectors.to_le_bytes());
            buf[0][510..].copy_from_slice(&[0x55, 0xAA]);
            return Ok(());
        }
        let lba = self.within(lba, buf.len());
        self.disk.read(lba, buf).await
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        let lba = self.within(lba, buf.len());
        self.disk.write(lba, buf).await
    }
    fn sector_count(&self) -> u32 {
        u32::MAX
    }
}

struct Patch<'a> {
    base: &'a Base,
    bytes: HashMap<usize, u8>,
}

impl Patch<'_> {
    fn put(&mut self, at: usize, n: usize, v: u64) {
        for (i, b) in v.to_le_bytes()[..n].iter().enumerate() {
            self.bytes.insert(at + i, *b);
        }
    }
    fn at(&self, at: usize) -> u8 {
        self.bytes.get(&at).copied().unwrap_or(self.base.image[at])
    }
    fn set_link(&mut self, c: u32, v: u32) {
        let (b, c) = (self.base, c as usize);
        match b.bits {
            12 => {
                let at = b.fat + c * 3 / 2;
                let old = u16::from_le_bytes([self.at(at), self.at(at + 1)]);
                let v = v as u16 & 0xFFF;
                self.put(at, 2, u64::from(if c % 2 == 0 { old & 0xF000 | v } else { old & 0xF | v << 4 }));
            }
            16 => self.put(b.fat + c * 2, 2, v.into()),
            _ => self.put(b.fat + c * 4, 4, v.into()),
        }
    }
}

fn hostile_cluster(r: &mut Rng, b: &Base) -> u32 {
    let n = b.clusters;
    let edges = [0, 1, 2, 3, n - 1, n, n + 1, n + 2, n + 3, 1 << 31, 0x0FFF_FFF7, 0x0FFF_FFF8, 0x0FFF_FFFF];
    match r.below(4) {
        0 | 1 => r.of(&b.used),
        2 => r.of(&edges),
        _ => u32::MAX - r.below(12) as u32,
    }
}

fn hostile_size(r: &mut Rng, b: &Base) -> u64 {
    let all = u64::from(b.clusters) * 512;
    let base = r.of(&[0, 512, 5400, 1 << 28, all, 1 << 31, 1 << 32, 1 << 33, 1 << 40, 1 << 41, 1 << 45, 1 << 63]);
    match r.below(4) {
        0 => base.wrapping_sub(1),
        1 => base + 1,
        2 => base.wrapping_sub(512),
        _ => base,
    }
}

/// Change one thing.
fn harm(r: &mut Rng, p: &mut Patch) {
    let b = p.base;
    let kinds = if b.record.is_some() { 12 } else { 10 };
    match r.below(kinds) {
        0..=2 => {
            let (c, v) = (r.of(&b.used), hostile_cluster(r, b));
            p.set_link(c, if r.below(4) == 0 { c } else { v });
        }
        3..=7 => {
            let s = &b.sets[r.below(b.sets.len())];
            let (cluster, size, what) = (hostile_cluster(r, b), hostile_size(r, b), r.below(9));
            if b.exfat {
                let stream = s[1];
                match what {
                    0..=2 => p.put(stream + 20, 4, cluster.into()),
                    3 | 4 => p.put(stream + 24, 8, size),
                    5 => p.put(stream + 8, 8, size),
                    // Contiguous or not, a folder or not.
                    6 => p.put(stream + 1, 1, r.next() & 3),
                    7 => p.put(s[0] + 4, 1, r.next() & 0x37),
                    _ => p.put(s[r.below(3)] + r.below(32), 1, r.next()),
                }
                if r.below(3) == 0 {
                    p.put(stream + 8, 8, size);
                    p.put(stream + 24, 8, size);
                    p.put(stream + 1, 1, 3);
                }
            } else {
                match what {
                    0..=3 => {
                        p.put(s[0] + 26, 2, cluster.into());
                        p.put(s[0] + 20, 2, (cluster >> 16).into());
                    }
                    4..=6 => p.put(s[0] + 28, 4, size),
                    7 => p.put(s[0] + 11, 1, r.next() & 0x37),
                    _ => p.put(s[0] + r.below(32), 1, r.next()),
                }
            }
        }
        8 if b.exfat => {
            let s = r.of(&b.system);
            match r.below(2) {
                0 => p.put(s + 20, 4, hostile_cluster(r, b).into()),
                _ => p.put(s + 24, 8, hostile_size(r, b)),
            }
        }
        8 | 9 => {
            let v = if r.below(2) == 0 { hostile_size(r, b) } else { hostile_cluster(r, b).into() };
            if b.exfat {
                let (at, n) =
                    r.of(&[(72, 8), (80, 4), (84, 4), (88, 4), (92, 4), (96, 4), (106, 2), (109, 1), (110, 1)]);
                p.put(at, n, if n == 1 { r.next() % 18 } else { v });
            } else {
                let (at, n) = r.of(&[
                    (13, 1),
                    (14, 2),
                    (16, 1),
                    (17, 2),
                    (19, 2),
                    (22, 2),
                    (32, 4),
                    (36, 4),
                    (40, 2),
                    (44, 4),
                    (48, 2),
                ]);
                p.put(at, n, if at == 13 { 1 << r.below(8) } else { v });
            }
        }
        _ => {
            // Three sets of 78 bytes from 16 on: cluster, offset, first cluster, size, flag, count.
            let at = b.record.unwrap() + 16 + 78 * r.below(3);
            match r.below(5) {
                0 => p.put(at, 4, hostile_cluster(r, b).into()),
                1 => p.put(at + 4, 4, [r.next() % 16 * 32, hostile_size(r, b)][r.below(2)]),
                2 => p.put(at + 8, 4, hostile_cluster(r, b).into()),
                3 => p.put(at + 21, 1, r.next()),
                _ => p.put(b.record.unwrap() + [4, 5, 12][r.below(3)], 1, r.next() % 4),
            }
        }
    }
}

/// Make the checksums right.
fn repair(p: &mut Patch) {
    let b = p.base;
    if b.exfat {
        for s in &b.sets {
            let count = (usize::from(p.at(s[0] + 1)) + 1).min(s.len());
            let sum = set_sum(s[..count].iter().map(|s| std::array::from_fn(|i| p.at(s + i))));
            p.put(s[0] + 2, 2, sum.into());
        }
        let sum = sum32((0..11 * 512).filter(|i| !matches!(i, 106 | 107 | 112)).map(|i| p.at(i)));
        (0..128).for_each(|i| p.put(11 * 512 + 4 * i, 4, sum.into()));
    }
    if let Some(r) = b.record {
        let sum = sum32((0..508).map(|i| p.at(r + i)));
        p.put(r + 508, 4, sum.into());
    }
}

/// How the cases went: mounted, and entries listed.
#[derive(Default)]
pub struct Tally {
    pub mounted: u32,
    pub listed: u64,
    pub read: u64,
}

/// One case, from damage to use. The same `seed` is the same case.
pub fn case(bases: &[Base], seed: u64, tally: &mut Tally) {
    let mut r = Rng(seed);
    let base = &bases[r.below(bases.len())];
    let mut p = Patch { base, bytes: HashMap::new() };
    for _ in 0..=r.below(4) {
        harm(&mut r, &mut p);
    }
    run(p, &mut r, tally);
}

/// Every entry of every image in turn says that it begins at `first` and has `size` bytes, in one run or not.
pub fn every_entry(bases: &[Base], first: u32, size: u64, tally: &mut Tally) {
    for base in bases.iter().filter(|b| b.record.is_none()) {
        for (n, s) in base.sets.iter().enumerate() {
            let mut p = Patch { base, bytes: HashMap::new() };
            if base.exfat {
                // Bit 1: in one run, without a chain in the FAT.
                p.put(s[1] + 1, 1, 1 | (n as u64 & 1) << 1);
                p.put(s[1] + 8, 8, size);
                p.put(s[1] + 20, 4, first.into());
                p.put(s[1] + 24, 8, size);
            } else {
                p.put(s[0] + 20, 2, (first >> 16).into());
                p.put(s[0] + 26, 2, first.into());
                p.put(s[0] + 28, 4, size);
            }
            run(p, &mut Rng(n as u64), tally);
        }
    }
}

/// `image`, in which every entry that begins at cluster `from` begins at `to` instead.
#[allow(dead_code)] // Only `not_ours.rs` needs it.
pub fn redirect(image: &[u8], from: u32, to: u32) -> Vec<u8> {
    let base = Base::new(image.to_vec());
    let mut p = Patch { base: &base, bytes: HashMap::new() };
    for s in &base.sets {
        if base.exfat && get(&base.image, s[1] + 20, 4) == u64::from(from) {
            p.put(s[1] + 20, 4, to.into());
        } else if !base.exfat && get(&base.image, s[0] + 26, 2) | get(&base.image, s[0] + 20, 2) << 16 == from.into() {
            p.put(s[0] + 26, 2, to.into());
            p.put(s[0] + 20, 2, (to >> 16).into());
        }
    }
    assert!(!p.bytes.is_empty(), "nothing begins at {from}");
    repair(&mut p);
    let bytes = p.bytes;
    let mut out = image.to_vec();
    bytes.into_iter().for_each(|(at, v)| out[at] = v);
    out
}

/// Free clusters before and after `/README.TXT` is removed from the exFAT image, when it says that it has `size` bytes
/// in one run from the first cluster of another file on.
pub fn remove_with_size(bases: &[Base], size: u64) -> (u32, u32) {
    let base = bases.iter().find(|b| b.exfat && b.record.is_none()).unwrap();
    // The name is the third slot, in UTF-16 from its third byte on.
    let named = |s: &&Vec<usize>, name: &[u8]| (0..name.len()).all(|i| base.image[s[2] + 2 + 2 * i] == name[i]);
    let find = |name| base.sets.iter().find(|s| named(s, name)).unwrap();
    let (readme, other) = (find(b"README.TXT"), find(b"frag b.bin"));
    let mut p = Patch { base, bytes: HashMap::new() };
    p.put(readme[1] + 1, 1, 3);
    p.put(readme[1] + 8, 8, size);
    p.put(readme[1] + 20, 4, get(&base.image, other[1] + 20, 4));
    p.put(readme[1] + 24, 8, size);
    repair(&mut p);
    let mut disk = OverlayDisk::new(&base.image);
    p.bytes.iter().for_each(|(at, v)| disk.patch(*at, *v));
    let mut slots = vec![CacheSlot::EMPTY; 3];
    let mut vol = block_on(Volume::mount(disk, &mut slots, MountOptions::default())).unwrap();
    let before = block_on(vol.free_clusters()).unwrap();
    let _ = block_on(vol.remove("/README.TXT"));
    (before, block_on(vol.free_clusters()).unwrap())
}

fn run(mut p: Patch, r: &mut Rng, tally: &mut Tally) {
    repair(&mut p);
    let base = p.base;
    let mut disk = OverlayDisk::new(&base.image);
    p.bytes.iter().for_each(|(at, v)| disk.patch(*at, *v));
    let sectors = (base.image.len() / 512) as u32;
    // Where sums of sector numbers are nearest to too much, or where a card has its first partition.
    let start = if r.below(2) == 0 { u32::MAX - sectors } else { 63 };
    let mut card = Card { disk, start, sectors, work: 0 };
    for _ in 0..2 {
        let mut slots = vec![CacheSlot::EMPTY; 3];
        let options = MountOptions { read_only: r.below(3) == 0, ..Default::default() };
        let Ok(mut vol) = block_on(Volume::mount(&mut card, &mut slots, options)) else { return };
        tally.mounted += 1;
        block_on(use_it(&mut vol, r, tally));
        block_on(vol.flush()).ok();
    }
}

type Vol<'v, 'd, 'c> = Volume<'c, &'v mut Card<'d>>;

/// What the firmware does with a card.
async fn use_it(vol: &mut Vol<'_, '_, '_>, r: &mut Rng, tally: &mut Tally) {
    let mut e = DirEntry::new();
    let mut buf = vec![0u8; 1536];
    // Every folder of the first levels, and the files in it.
    let mut paths = vec![String::new()];
    let mut n = 0;
    while let Some(path) = paths.get(n).cloned() {
        n += 1;
        let Ok(mut cur) = vol.open_dir(&path).await else { continue };
        let mut here = 0;
        while let Ok(true) = vol.read_dir(&mut cur, &mut e).await {
            tally.listed += 1;
            here += 1;
            let _ = (e.short_name(), e.created().to_fat(), e.modified().tenms());
            let name = format!("{path}/{}", e.name());
            if here < 40 && paths.len() < 60 {
                read_some(vol, &e, &mut buf, r, tally).await;
                let loc = e.locator();
                let _ = vol.open_at(loc, e.name()).await;
                let _ = vol.open_locator(loc, &mut e).await;
                let mut back = cur;
                let _ = vol.seek_dir(&mut back, r.next() as u32).await;
                paths.push(name);
            }
        }
    }
    let _ = vol.free_clusters().await;
    let mut stack = vec![vol.root(); 6];
    let mut asked = 0;
    let _ = vol
        .check(&mut stack, &mut e, &mut |_| {
            asked += 1;
            asked > 20_000
        })
        .await;
    let _ = vol.warm_walk("/Music").await;
    for _ in 0..8 {
        let path = paths[r.below(paths.len())].clone();
        let other =
            [&paths[r.below(paths.len())], "/Music/A new and rather long name.bin", "/new"][r.below(3)].to_owned();
        match r.below(9) {
            0 | 1 => change(vol, &path, &buf, r).await,
            2 => change(vol, &other, &buf, r).await,
            3 => drop(vol.rename(&path, &other).await),
            4 => drop(vol.remove(&path).await),
            5 => drop(vol.create_dir(&other).await),
            6 => {
                let mut at = [0; 200];
                let _ = vol.remove_tree(&path, &mut at, &mut e).await;
            }
            7 => {
                let mut walk = PathWalk::START;
                while let Ok(None) = vol.walk_step(&mut walk, &path, 16).await {}
            }
            _ => {
                let _ = vol.find_free_step(2).await;
                while let Ok(false) = vol.flush_step().await {}
            }
        }
    }
}

async fn read_some(vol: &mut Vol<'_, '_, '_>, e: &DirEntry, buf: &mut [u8], r: &mut Rng, tally: &mut Tally) {
    let Ok(mut f) = vol.open_entry(e) else { return };
    let first = r.below(2) == 0;
    if first {
        map(vol, &f).await;
    }
    for _ in 0..4 {
        let at = [0, f.size() / 2, f.size().saturating_sub(700), f.valid_length(), 1 << 32, r.next()][r.below(6)];
        f.seek(SeekFrom::Start(at));
        for _ in 0..12 {
            match vol.read(&mut f, buf).await {
                Ok(n) if n > 0 => tally.read += n as u64,
                _ => break,
            }
        }
    }
    if !first {
        map(vol, &f).await;
    }
}

async fn map(vol: &mut Vol<'_, '_, '_>, f: &File) {
    let mut it = vol.extents(f);
    // To the end: a chain in a circle must not go on for as long as the size says.
    while let Ok(Some(x)) = vol.next_extent(&mut it).await {
        vol.device().within(x.lba, x.sectors as usize);
    }
    let _ = vol.is_contiguous(f).await;
}

async fn change(vol: &mut Vol<'_, '_, '_>, path: &str, buf: &[u8], r: &mut Rng) {
    let mode = r.of(&[OpenMode::ReadWrite, OpenMode::Create, OpenMode::Truncate]);
    let Ok(mut f) = vol.open(path, mode).await else { return };
    for _ in 0..4 {
        let (size, valid) = (f.size(), f.valid_length());
        // The last leaves a gap that is 0 in 32 bits.
        let far = valid.saturating_add(1 << 32);
        let some = [0, 1, 700, size / 2, size.saturating_add(5000), 1 << 33, 1 << 63, r.next(), far][r.below(9)];
        let done = match r.below(5) {
            0 => vol.set_len(&mut f, some).await,
            1 => vol.rewrite(&mut f, &buf[..r.below(1500)]).await.map(drop),
            2 => {
                f.set_position(some);
                vol.write(&mut f, &buf[..r.below(1500)]).await.map(drop)
            }
            3 => vol.write(&mut f, &buf[..r.below(1500)]).await.map(drop),
            _ => vol.mark_valid(&mut f).await,
        };
        if matches!(done, Err(Error::Io(_))) {
            break;
        }
    }
    let _ = vol.close(f).await;
}
