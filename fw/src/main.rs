//! HandOS firmware: it sets up the hardware and starts the tasks.
//!
//! Core 1 belongs to the person: interface, display, keys and touch, so that
//! nothing on core 0 (radios, long calculations) can delay a frame. There,
//! [`hardware`] has a thread of its own above the interface.
#![no_std]
#![no_main]
// For a mark in the file, see `memory::try_psram`.
#![feature(asm_experimental_arch)]
// Some things are there for the console alone.
#![cfg_attr(feature = "release", allow(dead_code, unused_imports, unused_variables))]

#[cfg(all(feature = "release", any(feature = "measure", feature = "steps")))]
compile_error!("a release has nothing of the bench");

#[cfg(all(feature = "release", feature = "doze-trial"))]
compile_error!("a release has no console for the trial of sleeping");

#[cfg(feature = "bluetooth")]
extern crate alloc;

#[macro_use]
mod say;

mod apps;
mod awake;
#[cfg(feature = "bluetooth")]
mod bluetooth;
#[cfg(not(feature = "bluetooth"))]
#[path = "bluetooth_off.rs"]
mod bluetooth;
#[cfg(any(feature = "release", feature = "doze", feature = "card-reader"))]
mod cable;
mod card;
#[cfg(feature = "cellular")]
mod cell;
mod charge;
#[cfg(not(feature = "release"))]
mod console;
mod dice;
mod dog;
#[cfg(feature = "doze")]
mod doze;
mod flash;
#[cfg(feature = "lab")]
mod flash_lab;
mod hardware;
mod input;
#[cfg(feature = "glass")]
mod lab;
mod last;
mod light;
mod live;
mod lora;
#[cfg(feature = "lora-trial")]
mod lora_trial;
#[cfg(feature = "measure")]
mod measure;
mod memory;
mod mic;
mod motion;
mod music;
#[cfg(feature = "doze-trial")]
mod nap;
#[cfg(not(feature = "doze-trial"))]
#[path = "nap_off.rs"]
mod nap;
mod net;
mod off;
mod panel;
mod parts;
mod port;
mod post;
mod probe;
mod put;
#[cfg(feature = "card-reader")]
mod reader;
mod restart;
mod rune;
#[cfg(feature = "lab")]
mod rune_lab;
mod sha;
mod sound;
mod spi;
mod ssh;
#[cfg_attr(not(feature = "lab"), expect(dead_code, reason = "no screen uses all of it yet"))]
mod stamp;
mod system;
mod trial;
mod tunnel;
mod ui;
mod update;
#[cfg(not(feature = "release"))]
mod wanted;

use core::sync::atomic::{AtomicBool, Ordering};
use embassy_executor::Spawner;
use esp_hal::{
    clock::CpuClock,
    gpio::Pull,
    system::{Cpu, Stack},
    timer::timg::TimerGroup,
    uart::{Config as UartConfig, Uart},
    usb::usb_serial_jtag::UsbSerialJtag,
};
use esp_rtos::{CurrentThreadHandle, embassy::Executor, thread};
use hand_update::Stamp;
use last::Step;
use static_cell::{ConstStaticCell, StaticCell};

esp_bootloader_esp_idf::esp_app_desc!();

/// `cargo xtask sign` looks for it in the image. A build of 0 is no release.
#[used]
static STAMP: [u8; Stamp::LEN] = THIS.to_bytes();
const THIS: Stamp = Stamp { build: update::BUILD, interface: hand_rune_abi::VERSION };

// Without fw/vendor/argon2 unlocking would crash: see there.
const _: () = assert!(align_of::<argon2::Block>() <= 16);

/// A check that fails ends in an instruction that the processor refuses, and so
/// comes here as every other fault: `immediate-abort` in .cargo/config.toml. The
/// runtime calls it instead of its own handler, which would only fail again.
/// What the processor mends by itself, as its windows of registers, never comes. The
/// call to it does not reach into the flash.
#[unsafe(no_mangle)]
#[unsafe(link_section = ".rwtext")]
extern "C" fn __exception(cause: u32, _frame: *const u32) {
    end(Some(cause));
}

/// Only for a build without that.
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    end(None)
}

#[inline(never)]
fn end(cause: Option<u32>) -> ! {
    static AGAIN: AtomicBool = AtomicBool::new(false);
    // Printing can fail for the same reason, and then for ever.
    if AGAIN.swap(true, Ordering::Relaxed) {
        esp_hal::system::software_reset();
    }
    last::keep();
    dog::hurry();
    #[cfg(feature = "card-reader")]
    reader::fall();
    port::give_back();
    // 0 is the instruction that is none: a check has failed.
    println!("hand_panic cause={cause:?}");
    last::tell();
    rune::note_fall();
    // Start again soon: nobody watches the charger until then.
    esp_hal::delay::Delay::new().delay_millis(500);
    esp_hal::system::software_reset()
}

/// The interface.
static CORE_1: ConstStaticCell<Stack<{ 36 * 1024 }>> = ConstStaticCell::new(Stack::new());
static HARDWARE: ConstStaticCell<thread::Stack<{ 8 * 1024 }>> = ConstStaticCell::new(thread::Stack::new());
static UI_TASKS: StaticCell<Executor> = StaticCell::new();
static NET_TASKS: StaticCell<Executor> = StaticCell::new();

/// More for the radio, whose two halves need 80 KB together before anything is
/// connected. Panel experiments take their code's room from it.
/// What Bluetooth needs outside of the heap comes from here too, or the stack of
/// `main` would have less than 28 KB.
const RADIO_HEAP: usize =
    if cfg!(feature = "lab") { 12 * 1024 } else { 38 * 1024 } - if cfg!(feature = "bluetooth") { 1024 } else { 0 };

/// Above everything else, also above the threads of the radio.
const HIGHEST: usize = 31;

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    // For the radio only. The first part is what the start-up program used.
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: RADIO_HEAP);
    memory::paint_main();
    let p = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    // Before anything that can fail: without the serial port nobody gets in.
    #[cfg(feature = "card-reader")]
    reader::start();
    #[cfg(feature = "release")]
    cable::close();
    #[cfg(not(feature = "doze"))]
    esp_rtos::start(TimerGroup::new(p.TIMG0).timer0);
    #[cfg(feature = "doze")]
    {
        doze::start();
        let sleep = esp_rtos::sleep::configure(p.LPWR);
        esp_rtos::start_with_idle_hook(TimerGroup::new(p.TIMG0).timer0, sleep.light_sleep_hook);
    }
    println!("hand_boot version={} stamp={:?}", env!("CARGO_PKG_VERSION"), Stamp::find(core::hint::black_box(&STAMP)));
    dog::start();
    restart::forget_download();
    rune::learn_fall();
    last::start();
    live::start();
    // Rune and the search for stamps lie below, at 0.
    CurrentThreadHandle::get().set_priority(1);

    // All that changes the address space comes before core 1 runs. It borrows
    // CPU_CTRL, which starting core 1 consumes, so the compiler sees to that.
    flash::start(p.FLASH, &p.CPU_CTRL);
    trial::begin().await;
    parts::choose(trial::is_on());
    memory::start(p.PSRAM, &p.CPU_CTRL);
    input::start();
    flash::show(&p.CPU_CTRL);
    last::reached(Step::Memory);
    sha::start(p.SHA);
    let parts = hardware::Parts {
        rng: p.RNG,
        adc: p.ADC1,
        i2c: p.I2C0,
        sda: p.GPIO13,
        scl: p.GPIO14,
        spi: p.SPI2,
        dma: p.DMA_CH0,
        sck: p.GPIO36,
        mosi: p.GPIO33,
        miso: p.GPIO47,
        // Nobody on the shared SPI bus is selected.
        epd_cs: hardware::high(p.GPIO34.into()),
        card_cs: hardware::high(p.GPIO48.into()),
        lora: lora::Parts {
            cs: hardware::high(p.GPIO3.into()),
            // No supply before the owner wants it, and no reset line that feeds the chip without one.
            supply: hardware::low(p.GPIO46.into()),
            reset: hardware::low(p.GPIO4.into()),
            busy: hardware::input(p.GPIO6.into(), Pull::None),
            dio1: hardware::input(p.GPIO5.into(), Pull::Down),
        },
        epd_dc: hardware::high(p.GPIO35.into()),
        epd_busy: hardware::input(p.GPIO37.into(), Pull::None),
        keys: hardware::input(p.GPIO15.into(), Pull::Up),
        side_key: hardware::input(p.GPIO0.into(), Pull::Up),
        touch: hardware::input(p.GPIO12.into(), Pull::Up),
        touch_reset: p.GPIO38.into(),
        motor: hardware::low(p.GPIO2.into()),
        motion: hardware::input(p.GPIO21.into(), Pull::Down),
        light: light::Parts { ledc: p.LEDC, screen: p.GPIO45, keys: p.GPIO42 },
        sound: sound::Parts {
            // The other one is the only one that can filter what a microphone sends.
            i2s: p.I2S1,
            dma: p.DMA_CH1,
            bit_clock: p.GPIO7,
            data: p.GPIO8,
            left_right: p.GPIO9,
            power: hardware::low(p.GPIO41.into()),
        },
        microphone: mic::Parts { i2s: p.I2S0, dma: p.DMA_CH2, clock: p.GPIO18, data: p.GPIO17 },
    };
    let stack = CORE_1.take();
    memory::paint(ui::STACK, stack);
    let hardware_stack = HARDWARE.take();
    memory::paint("hardware", hardware_stack);
    esp_rtos::start_second_core(p.CPU_CTRL, stack, move || {
        thread::ThreadSpawner::from_static(hardware_stack)
            .with_name("hardware")
            .with_priority(HIGHEST)
            .with_pinned_to(Cpu::AppCpu)
            .spawn(move || hardware::run(parts))
            .detach();
        UI_TASKS.init(Executor::new()).run(|s| {
            s.spawn(ui::run().unwrap());
            s.spawn(port::sessions(s).unwrap());
        });
    });

    // The battery comes before all that is large.
    let guarded = hardware::READY.wait().await;
    last::reached(Step::Guarded);
    if update::stops() {
        // Nobody feeds the dog here: after three starts the firmware in the
        // other slot is back.
        core::future::pending::<()>().await;
    }
    panel::start();
    // The only one: it lives as long as the port's owner, for ever.
    let usb = UsbSerialJtag::new(p.USB_DEVICE, p.GPIO20, p.GPIO19, Default::default()).unwrap();
    #[cfg(feature = "release")]
    {
        // It has just opened the port.
        cable::close();
        spawner.spawn(port::doorkeeper().unwrap());
    }
    let (rx, tx) = usb.into_async().split();
    // `doze` watches USB. Each of the two would keep us awake for ever.
    #[cfg(feature = "doze")]
    {
        esp_hal::rtc_cntl::WakeLock::release();
        esp_hal::rtc_cntl::WakeLock::release();
    }
    spawner.spawn(memory::far(port::run(rx, tx)).unwrap());
    #[cfg(not(feature = "release"))]
    spawner.spawn(memory::far(memory::far_away(console::run())).unwrap());
    spawner.spawn(dog::beat().unwrap());
    spawner.spawn(flash::hands().unwrap());
    if parts::has(parts::SERVICES) {
        // Everything else on this thread waits meanwhile, also the console.
        dog::mark();
        ui::build(guarded);
        last::reached(Step::Built);
        println!("hand_boot built");
        sound::start();
        music::start();
    }
    spawner.spawn(memory::far(memory::far_away(live::minutes())).unwrap());
    if parts::has(parts::NET) {
        // SSH takes much stack and little time: it can have slow memory.
        // SAFETY: the bytes of a stack need not be initialised.
        let network = unsafe { memory::psram::<thread::Stack<{ 96 * 1024 }>>().assume_init_mut() };
        memory::paint("network", network);
        let wifi = p.WIFI;
        #[cfg(feature = "bluetooth")]
        let bt = p.BT;
        thread::ThreadSpawner::from_static(network)
            .with_name("network")
            .with_priority(1)
            .with_pinned_to(Cpu::ProCpu)
            .spawn(move || {
                NET_TASKS.init(Executor::new()).run(|s| {
                    s.spawn(memory::far(memory::far_away(net::run(s, wifi))).unwrap());
                    #[cfg(feature = "bluetooth")]
                    s.spawn(memory::far(memory::far_away(bluetooth::run(bt))).unwrap());
                    s.spawn(memory::wiper("network", &memory::LOCKED[0]).unwrap());
                })
            })
            .detach();
        ssh::start();
    }
    let uart = Uart::new(p.UART1, UartConfig::default().with_baudrate(hand_board::gps::BAUD))
        .unwrap()
        .with_rx(p.GPIO44)
        .with_tx(p.GPIO43)
        .into_async();
    // The line needs the clocks only while the receiver is on, and then
    // `live::gps` sees to it.
    esp_hal::rtc_cntl::WakeLock::release();
    let (supply, pulse) = (hardware::low(p.GPIO39.into()), hardware::input(p.GPIO1.into(), Pull::None));
    spawner.spawn(memory::far(memory::far_away(live::gps(uart, supply, pulse))).unwrap());

    if parts::has(parts::SERVICES) {
        spawner.spawn(memory::far(memory::far_away(apps::care())).unwrap());
        #[cfg(feature = "doze-trial")]
        spawner.spawn(memory::far(memory::far_away(nap::run())).unwrap());
        #[cfg(feature = "card-reader")]
        spawner.spawn(memory::far(memory::far_away(reader::watch())).unwrap());
    }
    #[cfg(feature = "cellular")]
    if parts::has(parts::SERVICES) {
        let parts = cell::Parts { uart: p.UART2, tx: p.GPIO10, rx: p.GPIO11, key: p.GPIO40 };
        spawner.spawn(cell::task(memory::far_away(cell::run(parts))).unwrap());
    }
    stamp::start();
    #[cfg(feature = "doze")]
    spawner.spawn(memory::far(memory::far_away(doze::watch())).unwrap());
    #[cfg(feature = "lab")]
    spawner.spawn(rune_lab::task().unwrap());
    last::reached(Step::Running);
    println!("hand_boot running");

    if parts::has(parts::SERVICES) {
        panel::STARTED.wait().await;
        input::send(input::What::Notice(hand_apps::Notice::Started)).await;
        // The page about it waits until the device is unlocked.
        if system::HAS_NEWS.load(Ordering::Relaxed) {
            input::send(input::What::Notice(hand_apps::Notice::Crashed)).await;
        }
        trial::get_well().await;
    }
}
