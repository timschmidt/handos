//! HandOS firmware. At this stage it identifies the board and shows the
//! design packet's screens on the panel, driven from the USB serial port:
//! `show N`, `count`, `clean`, `probe`, `gps`.
#![no_std]
#![no_main]

mod console;
mod probe;

use embassy_executor::Spawner;
use embassy_time::{Delay, Duration, Instant, Ticker};
use embedded_hal_async::spi::{ErrorType, Operation, SpiBus, SpiDevice};
use esp_hal::{
    Async,
    clock::CpuClock,
    dma_rx_buffer, dma_tx_buffer,
    gpio::{Input, InputConfig, Level, Output, OutputConfig},
    i2c::master::{Config as I2cConfig, I2c},
    spi::{
        Mode,
        master::{Address, Command, Config as SpiConfig, DataMode, Spi, SpiDma},
    },
    time::Rate,
    timer::timg::TimerGroup,
    uart::{Config as UartConfig, UartRx},
    usb::usb_serial_jtag::UsbSerialJtag,
};
use esp_println::println;
use static_cell::ConstStaticCell;
use uc8253::{Engine, FastDisplay, Frame, Preset, Uc8253};

esp_bootloader_esp_idf::esp_app_desc!();

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("hand_panic {info}");
    loop {}
}

const SPI_MHZ: u32 = 40;
const SCREENS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/screens.bin"));
const NAMES: &[&str] = &include!(concat!(env!("OUT_DIR"), "/names.rs"));

static ENGINE: ConstStaticCell<Engine> = ConstStaticCell::new(Engine::new(Preset::FPS30.ladder));
static TEST_ENGINE: ConstStaticCell<Engine> = ConstStaticCell::new(Engine::new(Preset::FPS30.ladder));
static FRAME: ConstStaticCell<Frame> = ConstStaticCell::new(Frame::white());

fn config(khz: u32) -> SpiConfig {
    SpiConfig::default().with_frequency(Rate::from_khz(khz)).with_mode(Mode::_0)
}

/// The display's share of the SPI bus. The panel answers on the data line it
/// listens on, so reads are half duplex, and slower.
struct EpdSpi {
    bus: SpiDma<'static, Async>,
    cs: Output<'static>,
}

impl ErrorType for EpdSpi {
    type Error = esp_hal::spi::Error;
}

impl SpiDevice for EpdSpi {
    async fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), Self::Error> {
        self.cs.set_low();
        let mut result = Ok(());
        for op in operations.iter_mut() {
            result = match op {
                Operation::Write(words) => SpiBus::write(&mut self.bus, words).await,
                Operation::Read(buf) => {
                    let _ = self.bus.apply_config(&config(1000));
                    let r = self.bus.half_duplex_read(DataMode::Single, Command::None, Address::None, 0, buf);
                    let _ = self.bus.apply_config(&config(SPI_MHZ * 1000));
                    r
                }
                Operation::Transfer(..) | Operation::TransferInPlace(_) => Ok(()),
                Operation::DelayNs(ns) => {
                    embedded_hal_async::delay::DelayNs::delay_ns(&mut Delay, *ns).await;
                    Ok(())
                }
            };
            if result.is_err() {
                break;
            }
        }
        self.cs.set_high();
        result
    }
}

fn load(frame: &mut Frame, n: usize) {
    let bytes = SCREENS[n * 9600..].as_chunks::<4>().0;
    for (w, b) in frame.words_mut().iter_mut().zip(bytes) {
        *w = u32::from_le_bytes(*b);
    }
}

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let mut p = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    esp_rtos::start(TimerGroup::new(p.TIMG0).timer0);

    let (rx, _tx) = UsbSerialJtag::new(p.USB_DEVICE, p.GPIO20, p.GPIO19, Default::default()).unwrap().split();
    spawner.spawn(console::read(rx).unwrap());

    // Nobody on the shared SPI bus is selected.
    let high = |pin| Output::new(pin, Level::High, OutputConfig::default());
    let _sd_cs = high(esp_hal::gpio::AnyPin::from(p.GPIO48));
    let mut lora_cs = high(p.GPIO3.into());
    let epd_cs = high(p.GPIO34.into());

    println!("hand_boot version={} screens={}", env!("CARGO_PKG_VERSION"), NAMES.len());
    let mut i2c = I2c::new(p.I2C0, I2cConfig::default().with_frequency(Rate::from_khz(100)))
        .unwrap()
        .with_sda(p.GPIO13)
        .with_scl(p.GPIO14);
    let revision = probe::revision(&mut i2c);
    println!("hand_revision {revision:?}");
    // On V1.0 this pin feeds the motion sensor; on V1.1 it resets the touch
    // controller. So only with a certain answer.
    let _imu_supply =
        (revision == probe::Revision::V1_0).then(|| Output::new(p.GPIO38, Level::High, OutputConfig::default()));
    embassy_time::Timer::after_millis(100).await;
    probe::scan(&mut i2c);
    probe::chips(&mut i2c);

    let mut lora_supply = Output::new(p.GPIO46, Level::High, OutputConfig::default());
    {
        let mut reset = Output::new(p.GPIO4, Level::High, OutputConfig::default());
        let mut busy = Input::new(p.GPIO6, InputConfig::default());
        let mut spi = Spi::new(p.SPI2.reborrow(), config(2000))
            .unwrap()
            .with_sck(p.GPIO36.reborrow())
            .with_mosi(p.GPIO33.reborrow())
            .with_miso(p.GPIO47);
        embassy_time::Timer::after_millis(10).await;
        probe::lora(&mut spi, &mut lora_cs, &mut reset, &mut busy);
    }
    lora_supply.set_low();

    let bus = Spi::new(p.SPI2, config(SPI_MHZ * 1000))
        .unwrap()
        .with_sck(p.GPIO36)
        .with_sio0(p.GPIO33)
        .with_dma(p.DMA_CH0)
        .with_buffers(dma_rx_buffer!(64).unwrap(), dma_tx_buffer!(1024).unwrap())
        .into_async();
    let driver = Uc8253::new(
        EpdSpi { bus, cs: epd_cs },
        Output::new(p.GPIO35, Level::High, OutputConfig::default()),
        Input::new(p.GPIO37, InputConfig::default()),
        Delay,
    );
    let mut display = FastDisplay::new(driver, ENGINE.take(), Preset::FPS30);
    display.temperature_compensation = true;
    // The automatic clean bleaches black that was already deepened (photographed
    // 2026-12-24, see docs/STATUS.md). `clean` erases ghosts instead.
    display.engine_mut().clean_after = 0;
    let frame = FRAME.take();
    let start = Instant::now();
    match display.cleanup(frame).await {
        Ok(()) => println!("hand_display ready ms={}", start.elapsed().as_millis()),
        Err(e) => println!("hand_display failed {e:?}"),
    }
    load(frame, 0);

    let mut gps = UartRx::new(p.UART1, UartConfig::default().with_baudrate(38_400)).unwrap().with_rx(p.GPIO44);
    let mut gps_supply = Output::new(p.GPIO39, Level::Low, OutputConfig::default());

    let mut tick = Ticker::every(Duration::from_hz(30));
    loop {
        tick.next().await;
        if let Err(e) = display.show(frame).await {
            println!("hand_display error {e:?}");
        }
        let Ok(line) = console::LINES.try_receive() else { continue };
        let mut words = line.text().split_whitespace();
        match (words.next(), words.next().and_then(|n| n.parse().ok())) {
            (Some("show"), Some(n)) if n < NAMES.len() => {
                load(frame, n);
                let _ = display.settle(frame).await;
                println!("hand_shown {n} {}", NAMES[n]);
            }
            (Some("count"), _) => println!("hand_count {}", NAMES.len()),
            (Some("clean"), _) => println!("hand_clean ok={}", display.cleanup(frame).await.is_ok()),
            (Some("probe"), _) => {
                println!("hand_revision {revision:?}");
                probe::scan(&mut i2c);
                probe::chips(&mut i2c);
            }
            (Some("selftest"), _) => {
                // Once per start: it needs a scheduler that has done nothing.
                if let Some(engine) = TEST_ENGINE.try_take() {
                    uc8253::selftest::run(engine, frame, |n, r, k, a, b| {
                        println!("hand_sum {n} {r} {k} {a:08x} {b:08x}")
                    });
                }
                println!("hand_selftest done");
            }
            (Some("gps"), _) => {
                // Only listening: four seconds of whatever the receiver says.
                gps_supply.set_high();
                let (mut buf, mut seen) = ([0u8; 64], 0);
                let until = Instant::now() + Duration::from_secs(4);
                while Instant::now() < until {
                    let n = gps.read_buffered(&mut buf).unwrap_or(0);
                    if n > 0 && seen < 400 {
                        println!("hand_gps {}", buf[..n].escape_ascii());
                    }
                    seen += n;
                    embassy_time::Timer::after_millis(5).await;
                }
                gps_supply.set_low();
                println!("hand_gps_total bytes={seen}");
            }
            _ => println!("hand_error unknown command"),
        }
    }
}
