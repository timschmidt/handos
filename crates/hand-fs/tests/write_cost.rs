//! What writing a file costs beside its data: sector writes for the FAT, the bitmap and folders, on cards as they are
//! sold (clusters of 32 to 128 KB), for a file in one piece and for one that finds every second cluster taken.
//! `-- --nocapture` prints the table of the README.

mod common;

use std::collections::HashMap;

use common::*;
use hand_fs::host::{FileDisk, HostError, block_on};
use hand_fs::{BlockDevice, CacheSlot, MountOptions, OpenMode, Sector, Volume};

/// A large card: what is written in runs is data, counted and forgotten.
struct Card {
    file: FileDisk,
    over: HashMap<u32, Sector>,
    data: u64,
    beside: u64,
    reads: u64,
}

impl BlockDevice for Card {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        self.reads += buf.len() as u64;
        self.file.read(lba, buf).await?;
        for (k, s) in buf.iter_mut().enumerate() {
            if let Some(o) = self.over.get(&(lba + k as u32)) {
                *s = *o;
            }
        }
        Ok(())
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        if let [s] = buf {
            self.beside += 1;
            self.over.insert(lba, *s);
        } else {
            self.data += buf.len() as u64;
        }
        Ok(())
    }
    fn sector_count(&self) -> u32 {
        self.file.sector_count()
    }
}

/// Extra sector writes (and reads) for `mb` MB, in one piece and in many.
fn cost(fmt: Fmt, mb: usize) -> [(u64, u64); 2] {
    let dir = scratch(&format!("cost-{}", fmt.label()));
    let img = dir.join("fs.img");
    make_image(&img, fmt);
    [false, true].map(|pieces| {
        let file = FileDisk::open(&img).unwrap();
        let card = Card { file, over: HashMap::new(), data: 0, beside: 0, reads: 0 };
        let mut c = vec![CacheSlot::EMPTY; 8];
        let mut vol = block_on(Volume::mount(card, &mut c, MountOptions::default())).unwrap();
        let block = vec![0x5A; 64 << 10];
        block_on(async {
            let mut f = vol.open("/film.bin", OpenMode::Create).await.unwrap();
            if pieces {
                // Two files by turns, then one of them goes.
                let cl = vol.cluster_size() as usize;
                let (mut a, one) = (vol.open("/a.bin", OpenMode::Create).await.unwrap(), vec![1; cl]);
                let mut b = vol.open("/b.bin", OpenMode::Create).await.unwrap();
                for _ in 0..(mb << 20) / cl + 1 {
                    vol.write(&mut a, &one).await.unwrap();
                    vol.write(&mut b, &one).await.unwrap();
                }
                vol.close(a).await.unwrap();
                vol.close(b).await.unwrap();
                vol.remove("/a.bin").await.unwrap();
                // Its clusters are freed in steps. Without them there were no gaps, and nothing was in pieces.
                while vol.tidy_step().await.is_err() {}
            }
            vol.flush().await.unwrap();
            let d = vol.device();
            (d.data, d.beside, d.reads) = (0, 0, 0);
            for _ in 0..mb * 16 {
                vol.write(&mut f, &block).await.unwrap();
            }
            vol.close(f).await.unwrap();
        });
        let d = vol.device();
        assert_eq!(d.data, mb as u64 * 2048);
        let cost = (d.beside, d.reads);
        let (runs, clusters) = block_on(async {
            let f = vol.open("/film.bin", OpenMode::Read).await.unwrap();
            let (mut it, mut n) = (vol.extents(&f), 0);
            while vol.next_extent(&mut it).await.unwrap().is_some() {
                n += 1;
            }
            (n, (mb << 20) / vol.cluster_size() as usize)
        });
        assert!(if pieces { runs > clusters / 2 } else { runs < 4 }, "{runs} pieces of {clusters} clusters");
        cost
    })
}

#[test]
fn a_sequential_write_costs_little_beside_its_data() {
    const MB: usize = 512;
    println!("{MB} MB in blocks of 64 KB, 8 cache slots; sector writes (reads) beside the data");
    for (fmt, name, most) in [
        (Fmt::Fat(32, 64, 8192), "FAT32, 32 KB clusters", [312, 616]),
        (Fmt::Fat(32, 128, 8192), "FAT32, 64 KB clusters", [160, 312]),
        (Fmt::ExFat(32 << 10, 8192), "exFAT, 32 KB clusters", [8, 360]),
        (Fmt::ExFat(128 << 10, 16384), "exFAT, 128 KB clusters", [8, 96]),
    ] {
        let r = cost(fmt, MB);
        println!("{name}: in one piece {} ({}), in many {} ({})", r[0].0, r[0].1, r[1].0, r[1].1);
        if std::env::var("COST_ONLY").is_err() {
            for (r, most) in r.iter().zip(most) {
                assert!(r.0 <= most, "{name}: {} sector writes, at most {most}", r.0);
                // Found on 2026-12-26: 996,476 reads in many pieces.
                assert!(r.1 <= 600, "{name}: {} sector reads", r.1);
            }
        }
    }
}
