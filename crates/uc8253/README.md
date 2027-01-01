# uc8253: 30 FPS e-paper driver for the LilyGO T-Deck Pro

This is an async, `no_std`, allocation-free driver for the UC8253 controller and
the GDEQ031T10 3.1" 240×320 panel. It is written against `embedded-hal` 1.0
and `embedded-hal-async` (`SpiDevice`, `OutputPin`, `InputPin + Wait`,
`DelayNs`), so it runs under embassy on any HAL. HandOS (`fw/`) uses it with esp-hal and
esp-rtos.

* **30 FPS sustained**, full screen, with no flashing. Each frame is one short
  refresh that moves every changed pixel one step toward its target.
* **Deep static black.** Once nothing changes, black pixels get boosted
  pulses, reaching 95 % of factory black within 1.5 s. A new frame still cuts
  in within one frame slot.
* **4-level grayscale**: `GrayFrame` (2 bits per pixel), with optional
  `embedded-graphics` support. Gray is history dependent: `show_exact`
  reaches every level from white. Levels reached from a deepened black page
  can still end darker than levels reached from white (measured at night;
  see FAST_MODE.md, "Grayscale").
* **DC balanced** for any content, by construction (host-tested).
* **Black that stays, stays black.** Source rails of ±10 V instead of the
  controller's ±15 V keep its gate supply from collapsing, and the source
  lines are discharged between rows; otherwise black that only holds while
  its neighbours change fades with every page (`lut::RAIL`,
  `lut::DISCHARGE`).
* **Automatic clean**: after sustained motion or several page changes the
  engine shakes white pixels in balanced pulses once the image
  settles (0.6 s, no black flash), erasing the ghosts that fast updates
  leave. `fast_clean` does the same on demand.
* Frame-rate presets for 15, 20 and 30 FPS, and rotation.
* Idle power-off with automatic wake-up, recovery from BUSY timeouts, and
  optional temperature compensation.
* **No wait after a rest.** Boosted black that must leave takes its boosts back
  in long refreshes, two pictures in 0.1 s. With `Engine::undo_in_motion` and
  one more bit per pixel, which may lie in slow memory, it does so within the
  normal refreshes while something moves. Then the old picture fades more
  slowly, by about 0.1 s in a simulation.
* **Moving text that can be read.** In a short refresh a pixel gets 12.5 ms
  of drive. Text that moves a pixel or two a picture is gone before it is
  dark: on film nothing of it can be seen at 36 to 71 px/s, and without
  boosts it never gets above 55 % of its contrast at rest. `Engine::stride`
  gives each picture a long refresh instead. On film, with 4 pulses and the
  ordinary voltage: 23 to 29 % at 13.6 pictures a second, and 40 to 42 % if
  each picture stays for two refreshes. `cargo run --release --example
  legibility --features graphics` compares such settings with a model of the
  panel that was fitted to these films.
* **No heap.** The driver needs 48.5 KiB in total: the scheduler, which
  should go in a `static`, and 440 bytes in the display struct. Planning any 1-bit refresh takes at most 1.41 ms on
  the ESP32-S3 (a full-screen inversion 1.08 ms) and a small change under
  0.1 ms, overlapped with the refresh in flight. Gray images run their
  black-and-white row pairs through the same 1-bit kernels. An unchanged
  image costs no CPU time.

Older measurements, taken at ±15 V, are in the driver's original repository
(docs/FAST_MODE.md), and so is a guide to every parameter (docs/TUNING.md).

## Wiring (T-Deck Pro)

| Signal | GPIO |
| --- | --- |
| SCK | 36 |
| MOSI (bidirectional for register reads) | 33 |
| CS | 34 |
| DC | 35 |
| BUSY (active low) | 37 |

The panel has no reset line. Use SPI mode 0 at 20 MHz. At 40 MHz it seems to
work, but one panel began to lose single bytes after days: from there on the
picture stands 8 dots further left, and nothing on the bus tells it. Keep the SD (48) and LoRa (3) chip selects high.

## 1-bit animation

```rust,no_run
use embedded_hal::digital::{InputPin, OutputPin};
use embedded_hal_async::{delay::DelayNs, digital::Wait, spi::SpiDevice};
use static_cell::ConstStaticCell;
use uc8253::{Engine, Error, FastDisplay, Frame, Preset, Uc8253};

// The scheduler holds 48 KB of per-pixel state: keep it off the stack.
static ENGINE: ConstStaticCell<Engine> = ConstStaticCell::new(Engine::new(Preset::FPS30.ladder));
static FRAME: ConstStaticCell<Frame> = ConstStaticCell::new(Frame::white());

async fn animate<SPI, DC, BUSY, D>(spi: SPI, dc: DC, busy: BUSY, delay: D) -> Result<(), Error<SPI::Error>>
where
    SPI: SpiDevice,
    DC: OutputPin,
    BUSY: InputPin + Wait,
    D: DelayNs,
{
    let driver = Uc8253::new(spi, dc, busy, delay);
    let mut display = FastDisplay::new(driver, ENGINE.take(), Preset::FPS30);
    let frame = FRAME.take();

    // Once at start-up: a factory refresh to white (about 3 s, flashes), then
    // the first image is drawn in fast mode.
    display.cleanup(frame).await?;

    for x in 0..200 {
        frame.clear(false); // false = white
        frame.fill_rect(x, 140, 40, 40, true);
        // `show` plans the refresh, waits for the previous one, uploads only
        // the changed rows and starts the refresh. It returns at once, so the
        // next frame renders while the panel works. Call it once per frame
        // slot (for example after `Ticker::every(Duration::from_hz(30)).next()`).
        display.show(frame).await?;
    }
    // Drive to full contrast (about 0.7 s). Later `show` calls on the
    // unchanged frame deepen black without flashing.
    display.settle(frame).await
}
# fn main() {}
```

`show` returns `Ok(None)` and does no work when nothing needs to change.
Keep calling it once per frame slot after an animation stops. While the image
is static it deepens black (about 1.5 s). After `idle_power_off` calls with
nothing to do, it powers the panel down. `Frame` tracks which row pairs
changed, so drawing only what moved keeps uploads and CPU time small.

## Grayscale with embedded-graphics

Enable the `graphics` feature. `GrayFrame` implements `DrawTarget<Color = Gray2>`,
where luma 0 is black and 3 is white. `Frame` implements `DrawTarget<Color = BinaryColor>`.

```rust,no_run
# #[cfg(feature = "graphics")]
# mod example {
use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_10X20},
    pixelcolor::Gray2,
    prelude::*,
    primitives::{PrimitiveStyle, Rectangle},
    text::Text,
};
use embedded_hal::digital::{InputPin, OutputPin};
use embedded_hal_async::{delay::DelayNs, digital::Wait, spi::SpiDevice};
use static_cell::ConstStaticCell;
use uc8253::{Error, FastDisplay, GrayFrame, Rotation};

static PAGE: ConstStaticCell<GrayFrame> = ConstStaticCell::new(GrayFrame::white());
static SCRATCH: ConstStaticCell<GrayFrame> = ConstStaticCell::new(GrayFrame::white());

pub async fn gray_page<SPI, DC, BUSY, D>(
    display: &mut FastDisplay<'_, SPI, DC, BUSY, D>,
) -> Result<(), Error<SPI::Error>>
where
    SPI: SpiDevice,
    DC: OutputPin,
    BUSY: InputPin + Wait,
    D: DelayNs,
{
    let page = PAGE.take();
    page.set_rotation(Rotation::Deg90); // landscape, 320 × 240
    for level in 0..4u8 {
        Rectangle::new(Point::new(level as i32 * 80, 0), Size::new(80, 160))
            .into_styled(PrimitiveStyle::with_fill(Gray2::new(level)))
            .draw(page)
            .unwrap();
    }
    Text::new("4 levels", Point::new(10, 200), MonoTextStyle::new(&FONT_10X20, Gray2::BLACK))
        .draw(page)
        .unwrap();

    // Gray depends on the direction a pixel arrives from: whitening pulses
    // act about 3x faster than darkening ones. `show_exact` first whitens
    // every pixel that must get lighter, then drives every pixel up to its
    // level, so each level looks the same whatever was on screen before
    // (about 1.5 s). The scratch frame is working memory.
    display.show_exact(page, SCRATCH.take()).await?;

    // Afterwards, animate gray content with plain `show` calls.
    Ok(())
}
# }
# fn main() {}
```

## Low power

```rust,no_run
use embedded_hal::digital::{InputPin, OutputPin};
use embedded_hal_async::{delay::DelayNs, digital::Wait, spi::SpiDevice};
use uc8253::{Error, FastDisplay, Frame, Preset};

async fn low_power<SPI, DC, BUSY, D>(
    display: &mut FastDisplay<'_, SPI, DC, BUSY, D>,
    frame: &mut Frame,
) -> Result<(), Error<SPI::Error>>
where
    SPI: SpiDevice,
    DC: OutputPin,
    BUSY: InputPin + Wait,
    D: DelayNs,
{
    // The 15 FPS preset uses longer pulses, which gives deeper black in
    // motion (85 % instead of 78 %) and fewer refreshes per second. Switching
    // presets takes a factory refresh (about 3 s).
    display.set_preset(Preset::FPS15, frame).await?;

    // Power the analog circuits down after 15 idle frame slots (the default
    // is 30). The next change powers the panel up again automatically, with
    // PON alone (40 ms) because registers, LUTs and RAM are kept.
    display.idle_power_off = 15;

    // Or power down explicitly: finish the drive and the deepening, then
    // power off. The image stays on the glass with no power.
    display.sleep(frame).await?;

    // The MCU can sleep here. The panel wakes on the next change:
    frame.fill_rect(0, 0, 240, 20, true);
    display.show(frame).await?;
    Ok(())
}
# fn main() {}
```

While nothing changes, `show` costs a few microseconds and sends nothing on
the bus. To use no CPU at all, stop calling it once it has returned `None`
for `idle_power_off` slots, or once `sleep` has returned.

## Errors and recovery

Every BUSY wait is bounded. If a refresh does not finish, `show` resets the
controller, re-enters fast mode, re-sends every row and continues.
`FastDisplay::recoveries` counts these resets, and `FastDisplay::recover`
does the same on demand. Pixels driven by the refresh that hung may be off
by one pulse until they next change.

## Ghosts after long animation

Sustained partial motion, smooth scrolling above all, leaves pixels that
last reversed from black slightly gray. The engine handles this by itself: once enough motion has
accumulated (`Engine::clean_after`, by default about 10 s of full-screen
motion or six to eight page changes), the next settled image gets 8
balanced +10 V / −10 V shakes of its white pixels (0.6 s, with a mild
dimming of white) before deepening resumes. A new frame interrupts the
clean. To clean at a moment of your choosing, for example on a page change,
call `display.fast_clean(frame, 8).await?`. To disable the automatic clean,
set `display.engine_mut().clean_after = 0`.

`cleanup` (factory waveform, with flashing) is the exact reset.

A device that sleeps without power for the panel can leave the cleaning out
when it wakes. Before the sleep, when `sleep` has returned,
`display.engine().stands(frame)` tells the charge of the black pixels if the
image is settled and they are all alike. Keep that number, and have the same
image again at the next start: `display.take_up(frame, charge).await?` goes on
from there in place of `cleanup`. If anybody may have drawn in between, clean.

## Temperature

Setting `temperature_compensation = true` reads the controller's internal
sensor at each factory refresh (`cleanup`, `full_refresh`, `set_preset`) and in
`take_up`.
At 15 °C and below it lengthens the pulses as the factory waveform tables do: 1.25×
up to 15 °C, 1.8× up to 10 °C, and 2.8× at 5 °C and below. This needs an
`SpiDevice` that supports 3-wire reads on the data line.

## Low-level API

`Uc8253` exposes the controller directly: `full_refresh`, `enter_fast` (any
`FastWaveform`), `load_luts`, `upload`, `set_window`, `start_refresh`,
`finish_refresh`, `power_off`, `resume`, `temperature`, `read` and `command`.
`Engine` can be driven without `FastDisplay`, for example over another
transport: `begin` plans a refresh, `encode` produces the two RAM planes,
and `commit` accounts for it.

## Cargo features

* `graphics`: `DrawTarget` for `Frame` (`BinaryColor`) and `GrayFrame`
  (`Gray2`), through `embedded-graphics-core`.
* `iram`: put the scheduler's hot loops in instruction RAM (link section
  `.rwtext`, as esp-hal's `#[ram]` does). Only enable it for targets whose
  linker script has that section. On the ESP32-S3 it avoids flash-cache
  misses: in a microbenchmark, the first run of straight-line code from
  flash took 30–90 times longer than later runs. The steady-state cost is
  the same.
  It takes 58 KiB: only 1-bit images at the 30 FPS preset's black rung and
  boosts (21 and 8) have kernels there. Gray images and other presets run
  the same code generically from flash.

## Tests

```bash
cargo test -p uc8253 --all-features   # scheduler simulation, driver bus traces, README examples
cargo clippy -p uc8253 --all-targets --all-features -- -D warnings
```
