//! The SD card, read only: [`hand_board::card`] has no way to write, and the
//! file system is told not to try.
use crate::{live, spi};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Delay, Instant};
use esp_hal::gpio::Output;
use esp_println::println;
use hand_board::card::{Card, Error, READ_KHZ, SECTOR, START_KHZ};
use hand_fs::{BlockDevice, CacheSlot, MountOptions, Sector, Volume};
use static_cell::ConstStaticCell;

type Spi = esp_hal::spi::Error;

/// The card and the bus it hangs on, which it holds for one sector at a time,
/// 0.5 ms, so that the display never waits long.
pub struct Reader {
    bus: &'static spi::Bus,
    card: Card<Output<'static>>,
}

impl Reader {
    /// Call it before the display uses the bus.
    pub async fn new(bus: &'static spi::Bus, select: Output<'static>) -> Self {
        let mut card = Card::new(select);
        let b = &mut *bus.lock().await;
        let _ = b.apply_config(&spi::config(START_KHZ));
        let _ = card.quiet(b).await;
        let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
        Self { bus, card }
    }

    async fn start(&mut self) -> Result<hand_board::card::Info, Error<Spi>> {
        let b = &mut *self.bus.lock().await;
        let _ = b.apply_config(&spi::config(START_KHZ));
        let result = self.card.start(b, &mut Delay).await;
        let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
        result
    }
}

impl BlockDevice for Reader {
    type Error = Error<Spi>;

    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), Self::Error> {
        for (sector, out) in (lba..).zip(buf) {
            let b = &mut *self.bus.lock().await;
            let _ = b.apply_config(&spi::config(READ_KHZ));
            let result = self.card.read(b, sector, out).await;
            let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
            result?;
        }
        Ok(())
    }

    async fn write(&mut self, _: u32, _: &[Sector]) -> Result<(), Self::Error> {
        Err(Error::Refused(24, 0))
    }

    fn sector_count(&self) -> u32 {
        self.card.info().map_or(0, |i| i.sectors)
    }
}

/// Look at the card again: the size, the file system and, for a number above
/// 0, the time to read so many sectors.
pub static LOOK: Signal<CriticalSectionRawMutex, u32> = Signal::new();

static CACHE: ConstStaticCell<[CacheSlot; 4]> = ConstStaticCell::new([CacheSlot::EMPTY; 4]);

#[embassy_executor::task]
pub async fn run(mut reader: Reader) {
    let cache = CACHE.take();
    let mut sectors = 0;
    loop {
        let start = Instant::now();
        match reader.start().await {
            Ok(info) => {
                println!("hand_card {} MB {info:?} ready_ms={}", info.sectors / 2048, start.elapsed().as_millis());
                speed(&mut reader, sectors.min(info.sectors)).await;
                let options = MountOptions { read_only: true, ..MountOptions::default() };
                match Volume::mount(&mut reader, cache, options).await {
                    Ok(v) => println!("hand_card format={:?} cluster_bytes={}", v.kind(), v.cluster_size()),
                    Err(e) => println!("hand_card no file system: {e:?}"),
                }
            }
            Err(e) => println!("hand_card {e:?} after_ms={}", start.elapsed().as_millis()),
        }
        live::set_card(reader.card.info().is_some());
        println!("hand_card done");
        sectors = LOOK.wait().await;
    }
}

async fn speed(reader: &mut Reader, sectors: u32) {
    if sectors == 0 {
        return;
    }
    let (start, mut worst) = (Instant::now(), 0);
    for s in 0..sectors {
        let one = Instant::now();
        if let Err(e) = reader.read(s, &mut [[0; SECTOR]]).await {
            println!("hand_card sector {s}: {e:?}");
            return;
        }
        worst = worst.max(one.elapsed().as_micros());
    }
    let us = start.elapsed().as_micros().max(1);
    println!("hand_card read_kB_s={} worst_sector_us={worst}", u64::from(sectors) * 512_000 / us);
}
