//! Command-sequence tests with a mock bus that simulates BUSY_N.

use core::cell::RefCell;
use core::convert::Infallible;
use core::task::Poll;
use std::rc::Rc;

use embassy_futures::block_on;
use embedded_hal::digital::{ErrorType as PinErrorType, InputPin, OutputPin};
use embedded_hal_async::{
    delay::DelayNs,
    digital::Wait,
    spi::{ErrorType, Operation, SpiDevice},
};
use uc8253::{Engine, FastDisplay, FastWaveform, Frame, GrayFrame, Kind, Preset, Rows, Uc8253};

#[derive(Default)]
struct Bus {
    dc_high: bool,
    /// (command, data bytes)
    log: Vec<(u8, Vec<u8>)>,
    busy: bool,
    /// BUSY has fallen since somebody began to watch the pin.
    fell: bool,
    /// Whoever sends a refresh is stopped until it is over.
    late: bool,
    /// The controller hangs: BUSY never rises, delays do complete.
    stuck: bool,
}

#[derive(Clone, Default)]
struct Shared(Rc<RefCell<Bus>>);

impl ErrorType for Shared {
    type Error = Infallible;
}
impl SpiDevice for Shared {
    async fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), Infallible> {
        let mut b = self.0.borrow_mut();
        for op in ops {
            if let Operation::Write(w) = op {
                if b.dc_high {
                    b.log.last_mut().unwrap().1.extend_from_slice(w);
                } else {
                    assert_eq!(w.len(), 1);
                    let cmd = w[0];
                    b.log.push((cmd, Vec::new()));
                    // Commands that start internal operations assert BUSY.
                    if matches!(cmd, 0x02 | 0x04 | 0x12) {
                        b.busy = !(cmd == 0x12 && b.late);
                        b.fell = true;
                    }
                }
            }
        }
        Ok(())
    }
}

struct Dc(Shared);
impl PinErrorType for Dc {
    type Error = Infallible;
}
impl OutputPin for Dc {
    fn set_low(&mut self) -> Result<(), Infallible> {
        self.0.0.borrow_mut().dc_high = false;
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        self.0.0.borrow_mut().dc_high = true;
        Ok(())
    }
}

/// BUSY_N: low while busy; waiting for high completes the operation.
struct Busy(Shared);
impl PinErrorType for Busy {
    type Error = Infallible;
}
impl InputPin for Busy {
    fn is_high(&mut self) -> Result<bool, Infallible> {
        Ok(!self.0.0.borrow().busy)
    }
    fn is_low(&mut self) -> Result<bool, Infallible> {
        Ok(self.0.0.borrow().busy)
    }
}
impl Wait for Busy {
    async fn wait_for_high(&mut self) -> Result<(), Infallible> {
        if self.0.0.borrow().stuck {
            core::future::pending::<()>().await
        }
        self.0.0.borrow_mut().busy = false;
        Ok(())
    }
    async fn wait_for_low(&mut self) -> Result<(), Infallible> {
        if !self.0.0.borrow().busy {
            core::future::pending::<()>().await
        }
        Ok(())
    }
    async fn wait_for_rising_edge(&mut self) -> Result<(), Infallible> {
        self.wait_for_high().await
    }
    async fn wait_for_falling_edge(&mut self) -> Result<(), Infallible> {
        self.0.0.borrow_mut().fell = false;
        core::future::poll_fn(|_| if self.0.0.borrow().fell { Poll::Ready(()) } else { Poll::Pending }).await;
        Ok(())
    }
    async fn wait_for_any_edge(&mut self) -> Result<(), Infallible> {
        Ok(())
    }
}

/// Delays never complete before BUSY in this mock (select picks the pin),
/// unless the controller is stuck.
struct NoDelay(Shared);
impl DelayNs for NoDelay {
    async fn delay_ns(&mut self, _ns: u32) {
        core::future::pending::<()>().await
    }
    async fn delay_us(&mut self, us: u32) {
        // Short fixed delays (after reset/power commands) must finish.
        if us <= 1_000 || self.0.0.borrow().stuck || self.0.0.borrow().late {
            return;
        }
        core::future::pending::<()>().await
    }
}

fn setup() -> (Shared, Uc8253<Shared, Dc, Busy, NoDelay>) {
    let bus = Shared::default();
    let d = Uc8253::new(bus.clone(), Dc(bus.clone()), Busy(bus.clone()), NoDelay(bus.clone()));
    (bus, d)
}

fn commands(bus: &Shared) -> Vec<u8> {
    bus.0.borrow().log.iter().map(|(c, _)| *c).collect()
}

#[test]
fn full_refresh_sequence() {
    let (bus, mut d) = setup();
    block_on(d.full_refresh(&Frame::white())).unwrap();
    assert_eq!(commands(&bus), [0x00, 0x00, 0x10, 0x13, 0x50, 0x04, 0x12, 0x02]);
    let log = &bus.0.borrow().log;
    assert_eq!(log[0].1, [0x1e, 0x0d]);
    assert_eq!(log[1].1, [0x1f, 0x0d]);
    assert_eq!(log[2].1.len(), 9600);
    assert_eq!(log[4].1, [0x97]);
}

#[test]
fn fast_mode_programs_registers_and_luts() {
    let (bus, mut d) = setup();
    block_on(d.enter_fast(&FastWaveform::default())).unwrap();
    let log = &bus.0.borrow().log;
    let cmds: Vec<u8> = log.iter().map(|(c, _)| *c).collect();
    assert_eq!(cmds, [0x00, 0x00, 0x01, 0xe3, 0x61, 0x30, 0x60, 0x82, 0x50, 0x20, 0x21, 0x22, 0x23, 0x24, 0x04]);
    assert_eq!(log[1].1, [0x37, 0x0d]);
    // Rails of +10 V and -10 V, and the source lines discharged between
    // rows: with the controller's defaults, black that only holds fades.
    assert_eq!(log[2].1, [0x03, 0x10, 0x26, 0x26, 0x0d]);
    assert_eq!(log[3].1, [0x04]);
    assert_eq!(log[4].1, [240, 0x01, 0xe0]); // 320 rows + 160 guard lines
    assert_eq!(log[5].1, [27]); // 160 Hz
    assert_eq!(log[6].1, [0x00]);
    assert_eq!(log[7].1, [0x00]); // VCOM_DC code 0 (-0.1 V) written explicitly
    assert_eq!(log[8].1, [0x57]);
    assert_eq!(log[9].1.len(), 56);
    assert_eq!(log[10].1.len(), 42);
}

#[test]
fn windowed_upload_sends_only_window_rows() {
    let (bus, mut d) = setup();
    block_on(d.enter_fast(&FastWaveform::default())).unwrap();
    bus.0.borrow_mut().log.clear();
    let a = [0u8; 9600];
    let b = [0xffu8; 9600];
    block_on(d.upload(&a, &b, Some(Rows { first: 10, last: 10 }))).unwrap();
    block_on(d.start_refresh()).unwrap();
    block_on(d.finish_refresh()).unwrap();
    let log = &bus.0.borrow().log;
    let cmds: Vec<u8> = log.iter().map(|(c, _)| *c).collect();
    assert_eq!(cmds, [0x91, 0x90, 0x10, 0x13, 0x90, 0x12]);
    // Single row widened to two; RAM rows are upside down: 479 - y
    // (468..=469 = 0x1d4..=0x1d5).
    assert_eq!(log[1].1, [0x00, 0xef, 0x01, 212, 0x01, 213, 0x00]);
    assert_eq!(log[2].1.len(), 60);
    assert_eq!(log[3].1.len(), 60);
    assert_eq!(log[4].1, log[1].1);
}

fn count(bus: &Shared, cmd: u8) -> usize {
    commands(bus).iter().filter(|&&c| c == cmd).count()
}

#[test]
fn fast_display_drives_deepens_flushes_and_sleeps() {
    let (bus, d) = setup();
    let mut engine = Box::new(Engine::new(Preset::FPS30.ladder));
    let mut disp = FastDisplay::new(d, &mut engine, Preset::FPS30);
    block_on(disp.full_refresh(&mut Frame::white())).unwrap();
    bus.0.borrow_mut().log.clear();
    let mut f = Box::new(Frame::white());
    f.fill_rect(16, 100, 40, 10, true);
    let u = block_on(disp.show(&mut *f)).unwrap().unwrap();
    assert_eq!(u.kind, Kind::Drive);
    assert_eq!((u.rows, u.cols, u.pairs), ((100, 109), (0, 29), 5));
    // First refresh after a factory refresh rewrites every pair.
    assert_eq!(u.rewritten, 160);
    // Mid-climb refreshes send nothing but the (now narrowed) window.
    bus.0.borrow_mut().log.clear();
    let u = block_on(disp.show(&mut *f)).unwrap().unwrap();
    assert_eq!(u.rewritten, 0);
    assert_eq!(commands(&bus), [0x90, 0x12]);
    assert_eq!(bus.0.borrow().log[0].1, [0, (9 << 3) | 7, 0x01, 114, 0x01, 123, 0]);
    block_on(disp.settle(&mut *f)).unwrap();
    // 20 rungs, then 8 boosted refreshes with the boost LUTs.
    bus.0.borrow_mut().log.clear();
    let mut deepen = 0;
    while let Some(u) = block_on(disp.show(&mut *f)).unwrap() {
        assert_eq!(u.kind, Kind::Deepen);
        assert_eq!((u.rows, u.cols), ((0, 319), (0, 29)));
        deepen += 1;
    }
    assert_eq!(deepen, 8);
    assert_eq!(count(&bus, 0x20), 1); // boost LUT loaded once
    assert_eq!(disp.engine().boosts_of(16, 100), 8);
    // The first idle call cleaned the boost codes; later ones do nothing
    // until the idle power-off.
    bus.0.borrow_mut().log.clear();
    for _ in 0..28 {
        assert!(block_on(disp.show(&mut *f)).unwrap().is_none());
    }
    assert!(commands(&bus).is_empty());
    block_on(disp.show(&mut *f)).unwrap();
    assert_eq!(commands(&bus), [0x02]);
    // Redrawing identical content does not wake the panel.
    f.fill_rect(16, 100, 40, 10, true);
    assert!(block_on(disp.show(&mut *f)).unwrap().is_none());
    assert_eq!(commands(&bus), [0x02]);
    // A change wakes it with PON alone (registers, LUTs and RAM were kept),
    // rewriting only the changed pairs; the deep pixels first give their
    // 8 boosts back.
    bus.0.borrow_mut().log.clear();
    f.fill_rect(16, 100, 40, 10, false);
    let u = block_on(disp.show(&mut *f)).unwrap().unwrap();
    assert_eq!(u.rewritten, 5);
    assert_eq!(commands(&bus)[0], 0x04);
    assert_eq!(count(&bus, 0x00), 0);
    let mut n = 1;
    while block_on(disp.show(&mut *f)).unwrap().is_some() {
        n += 1;
    }
    assert_eq!(n, 8 + 20);
}

/// A device that sleeps switches the supply off soon after the last change, and
/// asks the engine only then. The figures of its clock have to become as black
/// as when it is awake, and nothing may be left to do without the supply.
#[test]
fn a_page_that_stood_needs_no_cleaning() {
    let (_, d) = setup();
    let mut engine = Box::new(Engine::new(Preset::FPS30.ladder));
    let mut disp = FastDisplay::new(d, &mut engine, Preset::FPS30);
    let mut f = Box::new(Frame::white());
    f.fill_rect(16, 100, 40, 10, true);
    block_on(disp.cleanup(&mut *f)).unwrap();
    disp.engine_mut().rested(u32::MAX);
    block_on(disp.sleep(&mut *f)).unwrap();
    let charge = disp.engine().stands(&*f).expect("the budget was enough for all boosts");

    // The next start: another driver, another engine, the same page.
    let (bus, d) = setup();
    let mut engine = Box::new(Engine::new(Preset::FPS30.ladder));
    let mut disp = FastDisplay::new(d, &mut engine, Preset::FPS30);
    assert!(!block_on(disp.take_up(&mut *f, 0)).unwrap(), "no black is that pale");
    assert_eq!(commands(&bus), [], "nothing was sent for it");
    assert!(block_on(disp.take_up(&mut *f, charge)).unwrap());
    assert!(!commands(&bus).contains(&0x12), "no refresh");
    bus.0.borrow_mut().log.clear();
    assert!(block_on(disp.show(&mut *f)).unwrap().is_none(), "it is there already");
    for plane in [0x10, 0x13] {
        let sent: usize = bus.0.borrow().log.iter().filter(|c| c.0 == plane).map(|c| c.1.len()).sum();
        assert_eq!(sent, 9600, "what the controller held is not known, so all codes are sent");
    }
    f.clear(false);
    f.fill_rect(100, 20, 40, 10, true);
    assert!(block_on(disp.show(&mut *f)).unwrap().is_some());
    block_on(disp.sleep(&mut *f)).unwrap();
    assert_eq!(disp.engine().charge(20, 105), 0);
}

#[test]
fn a_supply_that_goes_off_soon_cuts_nothing() {
    let (bus, d) = setup();
    let mut engine = Box::new(Engine::new(Preset::FPS30.ladder));
    engine.set_up(Preset::FPS30.ladder);
    let mut disp = FastDisplay::new(d, &mut engine, Preset::FPS30);
    disp.idle_power_off = 300;
    let mut f = Box::new(Frame::white());
    block_on(disp.full_refresh(&mut *f)).unwrap();
    let limit = disp.engine().boosts;
    let mut most = 0;
    for minute in 0..200 {
        // One figure of the clock changes; sometimes a message comes, too.
        f.fill_rect(100 + minute % 3 * 12, 40, 10, 18, minute % 6 < 3);
        let (mut calm, mut slots) = (0, 0);
        loop {
            if slots == 15 && minute % 7 == 0 {
                f.fill_rect(20, 200, 90, 40, minute % 2 == 0);
            }
            calm = if block_on(disp.show(&mut *f)).unwrap().is_some() { 0 } else { calm + 1 };
            slots += 1;
            // As in fw/src/panel.rs.
            if calm > 12 && slots > 15 && disp.engine().finished() {
                block_on(disp.driver().power_off()).unwrap();
                break;
            }
            assert!(slots < 400, "minute {minute}: it stays on");
        }
        most = most.max(slots);
        for (x, y) in [(105, 45), (117, 45), (129, 45), (50, 220)] {
            let deep = if f.get(x, y) { limit } else { 0 };
            assert_eq!(disp.engine().boosts_of(x as usize, y as usize), deep, "minute {minute} at {x},{y}");
        }
        for _ in 0..3 {
            assert!(block_on(disp.show(&mut *f)).unwrap().is_none(), "minute {minute}");
        }
        assert!(!disp.engine().busy());
        // The rest of the minute.
        disp.engine_mut().rested(1700);
    }
    // Three seconds at most, instead of ten and more.
    assert!(most < 90, "{most}");
    assert_eq!(count(&bus, 0x04), count(&bus, 0x02));
}

#[test]
fn gray_frame_and_presets() {
    let (_bus, d) = setup();
    let mut engine = Box::new(Engine::new(Preset::FPS30.ladder));
    let mut disp = FastDisplay::new(d, &mut engine, Preset::FPS30);
    let mut g = Box::new(GrayFrame::white());
    g.fill_rect(0, 0, 240, 20, 1);
    block_on(disp.cleanup(&mut *g)).unwrap();
    assert_eq!(disp.engine().charge(5, 5), Preset::FPS30.ladder.dark);
    block_on(disp.set_preset(Preset::FPS15, &mut *g)).unwrap();
    assert_eq!(disp.pulse(), 7);
    block_on(disp.settle(&mut *g)).unwrap();
    assert_eq!(disp.engine().charge(5, 5), Preset::FPS15.ladder.dark);
}

#[test]
fn busy_timeout_recovers() {
    let (bus, d) = setup();
    let mut engine = Box::new(Engine::new(Preset::FPS30.ladder));
    let mut disp = FastDisplay::new(d, &mut engine, Preset::FPS30);
    block_on(disp.full_refresh(&mut Frame::white())).unwrap();
    let mut f = Box::new(Frame::white());
    f.fill_rect(0, 0, 8, 2, true);
    block_on(disp.show(&mut *f)).unwrap();
    bus.0.borrow_mut().stuck = true;
    // The in-flight refresh never ends: the next show resets the controller.
    let r = block_on(disp.show(&mut *f));
    assert!(r.is_err(), "reset waits on a stuck controller too");
    bus.0.borrow_mut().stuck = false;
    bus.0.borrow_mut().busy = false;
    bus.0.borrow_mut().log.clear();
    block_on(disp.recover()).unwrap();
    let u = block_on(disp.show(&mut *f)).unwrap().unwrap();
    assert_eq!(u.rewritten, 160);
    assert!(disp.recoveries >= 1);
}

/// The driver's own RAM (engine plus display state, excluding the
/// application's image) stays within 49 KiB, measured on the 64-bit host
/// where pointers and the mock peripherals are larger than on the ESP32-S3.
#[test]
fn driver_ram_within_49k() {
    let engine = core::mem::size_of::<Engine>();
    let display = core::mem::size_of::<FastDisplay<'static, Shared, Dc, Busy, NoDelay>>();
    println!("engine {engine} B, display {display} B, total {} B", engine + display);
    assert!(engine + display <= 49 * 1024, "{} B", engine + display);
}

/// Net drive of one refresh in volt-frames, read from the bytes sent to the
/// controller: the rails from R01h, the levels and frame counts from the LUTs.
/// Order: white-driven, black-driven and held pixels.
fn net_drive(log: &[(u8, Vec<u8>)]) -> [i32; 3] {
    let last = |cmd: u8| &log.iter().rev().find(|(c, _)| *c == cmd).unwrap().1;
    let (vsh, vsl) = (24 + 2 * i32::from(last(0x01)[2]), 24 + 2 * i32::from(last(0x01)[3]));
    let level = |b: u8| [0, vsh, -vsl, i32::MAX][usize::from(b >> 6)];
    let vcom = last(0x20);
    [0x21, 0x24, 0x22].map(|cmd| {
        let lut = last(cmd);
        (1..5).map(|i| i32::from(lut[i] & 63) * (level(lut[i]) - level(vcom[i]))).sum()
    })
}

/// Every pixel's charge must equal what the controller was told to give it:
/// a boost and its undo cancel exactly, a clean gives nothing, held pixels
/// get nothing, for every preset.
#[test]
fn every_refresh_kind_balances_in_volts() {
    for preset in [Preset::FPS30, Preset::FPS20, Preset::FPS15] {
        let (bus, d) = setup();
        let mut engine = Box::new(Engine::new(preset.ladder));
        let mut disp = FastDisplay::new(d, &mut engine, preset);
        let mut f = Box::new(Frame::white());
        block_on(disp.full_refresh(&mut *f)).unwrap();
        disp.engine_mut().clean_after = 1;
        let mut seen = [None; 4];
        for black in [true, false] {
            f.clear(black);
            while let Some(u) = block_on(disp.show(&mut *f)).unwrap() {
                let net = net_drive(&bus.0.borrow().log);
                assert_eq!(*seen[u.kind as usize].get_or_insert(net), net);
            }
        }
        let pulse = i32::from(preset.pulse) * 100;
        let boost = i32::from(preset.boost_units) * pulse;
        assert_eq!(seen[Kind::Drive as usize], Some([-pulse, pulse, 0]));
        assert_eq!(seen[Kind::Deepen as usize], Some([0, boost, 0]));
        assert_eq!(seen[Kind::Undo as usize], Some([-boost, pulse, 0]));
        assert_eq!(seen[Kind::Clean as usize], Some([0, 0, 0]));
    }
}

/// A frame slot holds the refresh and a full upload of both planes (4 ms at
/// 40 MHz, 5 ms with encoding and commands).
#[test]
fn presets_fit_their_frame_slots() {
    for (preset, slot_us) in [(Preset::FPS30, 33_333), (Preset::FPS20, 50_000), (Preset::FPS15, 66_666)] {
        assert!(preset.refresh_us() + 5_000 <= slot_us, "{} us", preset.refresh_us());
    }
}

/// A moving picture gets one long refresh over the whole panel, with tables
/// that fit the drive the engine accounts, also after that was changed.
#[test]
fn strides_load_their_own_tables() {
    let (bus, d) = setup();
    let mut engine = Box::new(Engine::new(Preset::FPS30.ladder));
    engine.stride = Some(12);
    let mut disp = FastDisplay::new(d, &mut engine, Preset::FPS30);
    block_on(disp.full_refresh(&mut Frame::white())).unwrap();
    let mut f = Box::new(Frame::white());
    // 8 frames at twice the voltage, 8 at the normal one, 2 of ground.
    assert_eq!(disp.stride_us(), 18 * 6250);
    let mut black = true;
    for (stride, to) in [(Some(12), 12), (Some(12), 8), (Some(8), 16)] {
        disp.engine_mut().stride = stride;
        f.fill_rect(16, 100, 40, 10, black);
        black = !black;
        bus.0.borrow_mut().log.clear();
        let u = block_on(disp.show(&mut *f)).unwrap().unwrap();
        assert_eq!((u.kind, u.rows, u.cols), (Kind::Stride, (0, 319), (0, 29)));
        assert_eq!(disp.engine().charge(16, 100), to);
        // The tables stay as long as the stride does.
        assert_eq!(count(&bus, 0x20), usize::from(to != 8));
    }
    assert_eq!(disp.stride_us(), 14 * 6250);
}

/// The controller as far as its glass is concerned: it takes the bytes of the
/// bus and adds up the drive that every pixel really gets.
struct Glass {
    /// The two banks of codes as they lie in its memory, 480 rows of 30
    /// bytes, and which of them it calls old.
    banks: [Vec<u8>; 2],
    old: usize,
    window: [usize; 4],
    /// Drive in frames at the normal voltage for white, black and held.
    dose: [i32; 3],
    tables: [Vec<u8>; 5],
    fast: bool,
    power: bool,
    net: Vec<i32>,
    refreshes: usize,
}

impl Glass {
    fn new() -> Self {
        Glass {
            banks: [vec![0; 480 * 30], vec![0; 480 * 30]],
            old: 0,
            window: [0; 4],
            dose: [0; 3],
            tables: Default::default(),
            fast: false,
            power: false,
            net: vec![0; 240 * 320],
            refreshes: 0,
        }
    }

    fn take(&mut self, bus: &Shared) {
        for (cmd, data) in bus.0.borrow_mut().log.drain(..) {
            match cmd {
                0x00 => (self.fast, self.power) = (data[0] == 0x37, false),
                0x04 => self.power = true,
                0x02 => self.power = false,
                0x90 => {
                    let row = |i: usize| usize::from(data[i]) << 8 | usize::from(data[i + 1]);
                    self.window = [usize::from(data[0]) / 8, usize::from(data[1]) / 8, row(2), row(4)];
                }
                0x20..=0x24 => self.tables[usize::from(cmd - 0x20)] = data,
                0x10 | 0x13 if self.fast => {
                    let [c0, c1, r0, r1] = self.window;
                    let bank = &mut self.banks[self.old ^ usize::from(cmd == 0x13)];
                    let mut bytes = data.iter();
                    for row in r0..=r1 {
                        for b in &mut bank[row * 30 + c0..=row * 30 + c1] {
                            *b = *bytes.next().expect("too few codes");
                        }
                    }
                    assert!(bytes.next().is_none(), "too many codes");
                }
                0x12 => self.refresh(),
                _ => {}
            }
        }
    }

    fn refresh(&mut self) {
        assert!(self.power, "a refresh without supply");
        if !self.fast {
            // The factory waveform to white, as far as this test uses it.
            self.net.fill(0);
            return;
        }
        // Tables: vcom, white (1, 1), held, held, black (0, 0).
        for (dose, table) in self.dose.iter_mut().zip([1, 4, 2]) {
            let level = |t: usize, i: usize| [0i32, 1, -1][usize::from(self.tables[t][i] >> 6)];
            *dose = (1..5).map(|i| i32::from(self.tables[table][i] & 63) * (level(table, i) - level(0, i))).sum();
        }
        let [c0, c1, r0, r1] = self.window;
        let [old, new] = [&self.banks[self.old], &self.banks[self.old ^ 1]];
        for row in r0.max(160)..=r1 {
            let y = 479 - row;
            for x in c0 * 8..(c1 + 1) * 8 {
                let bit = |b: &[u8]| b[row * 30 + x / 8] & 0x80 >> (x % 8) != 0;
                self.net[y * 240 + x] += match (bit(old), bit(new)) {
                    (true, true) => self.dose[0],
                    (false, false) => self.dose[1],
                    _ => self.dose[2],
                };
            }
        }
        self.old ^= 1;
        self.refreshes += 1;
    }

    fn check(&self, engine: &Engine, pulse: i32, at: &str) {
        for (i, net) in self.net.iter().enumerate() {
            let believed = engine.net_drive(i % 240, i / 240) as i32 * pulse;
            assert_eq!(*net, believed, "pixel ({}, {}) {at}, refresh {}", i % 240, i / 240, self.refreshes);
        }
    }
}

/// Pages, movements and long rests as the firmware shows them, down to the
/// bytes on the bus: what the glass gets is what the engine believes, also
/// after the supply was off and with every way to take boosts back.
#[test]
fn the_glass_gets_what_the_engine_believes() {
    let page = |f: &mut Frame, kind: u32, at: i32| {
        f.clear(false);
        match kind {
            // A solid figure, like the hand of the start picture.
            0 => (0..5).for_each(|i| f.fill_rect(70 + i * 22, 60 + (i - 2).abs() * 12, 15, 170, true)),
            // Large digits in frames, like the keypad.
            1 => (0..12).for_each(|i| f.fill_rect(20 + i % 3 * 70, 90 + i / 3 * 50, 9, 30, true)),
            // Lines of text.
            _ => (0..200).for_each(|i| f.fill_rect(12 + i * 37 % 211, 30 + i / 8 * 14 - at, 2 + i % 5, 9, true)),
        }
    };
    for (run, (slots, stride)) in
        [(0, None), (8, None), (255, None), (8, Some(4)), (8, Some(12))].into_iter().enumerate()
    {
        let (bus, d) = setup();
        let mut engine = Box::new(Engine::new(Preset::FPS30.ladder));
        engine.undo_in_motion(Box::leak(Box::new([0x1234_5678; uc8253::frame::WORDS])));
        (engine.motion_slots, engine.stride) = (slots, stride);
        let mut disp = FastDisplay::new(d, &mut engine, Preset::FPS30);
        disp.idle_power_off = 300;
        let mut glass = Glass::new();
        let mut f = Box::new(Frame::white());
        page(&mut f, 0, 0);
        block_on(disp.cleanup(&mut *f)).unwrap();
        glass.take(&bus);
        glass.check(disp.engine(), 2, "after the start");
        let mut off = 0;
        for (kind, moves, rest) in
            [(0, 0, 400), (2, 30, 5), (1, 0, 400), (2, 9, 2), (0, 0, 40), (2, 40, 700), (1, 0, 9), (2, 0, 400)]
        {
            // The supply may be woken by a key, before there is a picture.
            if rest == 700 || rest == 5 {
                block_on(disp.driver().resume()).unwrap();
            }
            page(&mut f, kind, 0);
            for i in 0..=moves + rest {
                if (1..=moves).contains(&i) {
                    page(&mut f, kind, i * 3 / 2);
                }
                // Now and then both cores stand still for longer than a refresh.
                bus.0.borrow_mut().late = (i + run as i32) % 5 == 0;
                // Small changes in between go in short refreshes.
                disp.engine_mut().stride = stride.filter(|_| i % 4 != 1);
                block_on(disp.show(&mut *f)).unwrap();
                block_on(disp.wait()).unwrap();
                glass.take(&bus);
                if i % 7 == 0 || i == moves + rest {
                    glass.check(disp.engine(), 2, "in between");
                }
            }
            off += usize::from(!glass.power);
        }
        assert!(off >= 3, "{off}");
        f.clear(false);
        for _ in 0..200 {
            block_on(disp.show(&mut *f)).unwrap();
        }
        glass.take(&bus);
        assert!(glass.net.iter().all(|n| *n == 0));
    }
}
