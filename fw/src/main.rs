//! HandOS firmware: it sets up the hardware and starts the tasks.
//!
//! Core 1 belongs to the person: interface, display, keys and touch, so that
//! nothing on core 0 (radios, long calculations) can delay a frame. There,
//! [`hardware`] has a thread of its own above the interface.
#![no_std]
#![no_main]

mod card;
mod charge;
mod console;
mod hardware;
mod input;
#[cfg(feature = "lab")]
mod lab;
mod live;
#[cfg(feature = "lab")]
mod measure;
mod memory;
mod net;
mod panel;
mod probe;
mod spi;
mod ui;

use embassy_executor::Spawner;
use esp_hal::{
    clock::CpuClock,
    gpio::Pull,
    system::{Cpu, Stack},
    timer::timg::TimerGroup,
    uart::{Config as UartConfig, Uart},
    usb::usb_serial_jtag::UsbSerialJtag,
};
use esp_println::println;
use esp_rtos::{embassy::Executor, thread};
use hand_apps::fake::Fake;
use static_cell::{ConstStaticCell, StaticCell};

esp_bootloader_esp_idf::esp_app_desc!();

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("hand_panic {info}");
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
const RADIO_HEAP: usize = if cfg!(feature = "lab") { 12 * 1024 } else { 42 * 1024 };

/// Above everything else, also above the threads of the radio.
const HIGHEST: usize = 31;

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    // For the radio only. The first part is what the start-up program used.
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: RADIO_HEAP);
    memory::paint_main();
    let p = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    esp_rtos::start(TimerGroup::new(p.TIMG0).timer0);
    println!("hand_boot version={}", env!("CARGO_PKG_VERSION"));

    // Before core 1 runs: this takes the flash away for a moment.
    memory::start(p.PSRAM);
    panel::start();
    let parts = hardware::Parts {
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
        _lora_cs: hardware::high(p.GPIO3.into()),
        // No supply: the radio stays silent.
        _lora_supply: hardware::low(p.GPIO46.into()),
        epd_dc: hardware::high(p.GPIO35.into()),
        epd_busy: hardware::input(p.GPIO37.into(), Pull::None),
        keys: hardware::input(p.GPIO15.into(), Pull::Up),
        side_key: hardware::input(p.GPIO0.into(), Pull::Up),
        touch: hardware::input(p.GPIO12.into(), Pull::Up),
        touch_reset: p.GPIO38.into(),
        motor: hardware::low(p.GPIO2.into()),
    };
    let stack = CORE_1.take();
    memory::paint("interface", stack);
    let hardware_stack = HARDWARE.take();
    memory::paint("hardware", hardware_stack);
    esp_rtos::start_second_core(p.CPU_CTRL, stack, move || {
        thread::ThreadSpawner::from_static(hardware_stack)
            .with_name("hardware")
            .with_priority(HIGHEST)
            .with_pinned_to(Cpu::AppCpu)
            .spawn(move || hardware::run(parts))
            .detach();
        UI_TASKS.init(Executor::new()).run(|s| s.spawn(ui::run().unwrap()));
    });

    // The packet's invented data: 61 KB that nobody needs quickly. Making it
    // takes twice that on the stack, so it is done on one in PSRAM.
    memory::with_large_stack(|| ui::SYSTEM.signal(memory::psram().write(Fake::new())));

    let (rx, _tx) = UsbSerialJtag::new(p.USB_DEVICE, p.GPIO20, p.GPIO19, Default::default()).unwrap().split();
    spawner.spawn(console::run(rx).unwrap());
    spawner.spawn(live::minutes().unwrap());
    // SSH takes much stack and little time: it can have slow memory.
    // SAFETY: the bytes of a stack need not be initialised.
    let network = unsafe { memory::psram::<thread::Stack<{ 96 * 1024 }>>().assume_init_mut() };
    memory::paint("network", network);
    let (wifi, bt) = (p.WIFI, p.BT);
    thread::ThreadSpawner::from_static(network)
        .with_name("network")
        .with_pinned_to(Cpu::ProCpu)
        .spawn(move || NET_TASKS.init(Executor::new()).run(|s| s.spawn(net::run(s, wifi, bt).unwrap())))
        .detach();
    let uart = Uart::new(p.UART1, UartConfig::default().with_baudrate(hand_board::gps::BAUD))
        .unwrap()
        .with_rx(p.GPIO44)
        .with_tx(p.GPIO43)
        .into_async();
    let (supply, pulse) = (hardware::low(p.GPIO39.into()), hardware::input(p.GPIO1.into(), Pull::None));
    spawner.spawn(live::gps(uart, supply, pulse).unwrap());

    panel::STARTED.wait().await;
    input::send(input::What::Notice(hand_apps::Notice::Started)).await;
}
