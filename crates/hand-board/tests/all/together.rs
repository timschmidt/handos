//! All chips on one bus, as on the board.
use hand_board::charger::{self, Charger, Settings};
use hand_board::gauge::{self, Gauge};
use hand_board::haptics::Effect;
use hand_board::keyboard::{self, Keyboard};
use hand_board::motion::{self, Motion};
use hand_board::touch::QUIET_MS;

use crate::sim::{Bhi260, Bq25896, Bq27220, Dice, Kind, Tca8418};
use crate::{block_on, haptics, touch};

/// Random faults on a bus with everybody: every driver returns, and works again when the bus does.
#[test]
fn everybody_recovers() {
    let mut image = vec![7; 1024];
    image[..2].copy_from_slice(&[0x2B, 0x66]);
    for seed in 0..60 {
        let (bus, _, mut touch) = touch::fixture(Kind::Cst328);
        let (_, mut haptics) = haptics::attach(&bus);
        bus.attach(charger::ADDRESS, Bq25896::new());
        bus.attach(gauge::ADDRESS, Bq27220::new());
        bus.attach(keyboard::ADDRESS, Tca8418::default());
        bus.attach(motion::ADDRESS, Bhi260::new(image.clone()));
        let mut charger = Charger::new(bus.clone(), bus.time.clone());
        let mut gauge = Gauge::new(bus.clone(), bus.time.clone());
        let mut keyboard = Keyboard::new(bus.clone(), bus.time.clone());
        let mut motion = Motion::new(bus.clone(), bus.time.clone());
        bus.time.pass_ms(1);

        let mut faults = Dice(seed);
        bus.fail(move |_, _| (faults.below(15) == 0).then(|| faults.fault()));
        for _ in 0..5 {
            let _ = block_on(touch.start());
            let _ = block_on(charger.start(Settings::default()));
            let _ = block_on(gauge.set_design_capacity());
            let _ = block_on(motion.boot(image.as_slice(), image.len()));
            for _ in 0..10 {
                bus.time.pass_ms(1000);
                let _ = block_on(touch.read());
                let _ = block_on(haptics.play(Effect::Tap));
                let _ = block_on(charger.check());
                let _ = block_on(gauge.read());
                let _ = block_on(keyboard.service(|_, _| {}));
                let _ = block_on(motion.service(|_| {}));
            }
        }
        bus.work();
        bus.time.pass_ms(2000);
        block_on(touch.start()).unwrap();
        block_on(touch.read()).unwrap();
        block_on(haptics.play(Effect::Tap)).unwrap();
        block_on(charger.start(Settings::default())).unwrap();
        block_on(gauge.set_design_capacity()).unwrap();
        bus.time.pass_ms(1000);
        assert_eq!(block_on(gauge.read()).unwrap().design_mah, 1400);
        block_on(keyboard.service(|_, _| {})).unwrap();
        block_on(motion.boot(image.as_slice(), image.len())).unwrap();
        block_on(motion.service(|_| {})).unwrap();
    }
}

/// While the CST66xx starts, its loader sits on the address of the haptic driver; the bus of the simulation stops the
/// test when both answer. After `start` the address is free.
#[test]
fn the_loader_of_the_touch_controller_is_gone_after_start() {
    let (bus, _, mut touch) = touch::fixture(Kind::Cst66xx);
    let (_, mut haptics) = haptics::attach(&bus);
    let before = bus.time.ms();
    block_on(touch.start()).unwrap();
    assert!(bus.time.ms() - before >= u64::from(QUIET_MS));
    block_on(haptics.play(Effect::Key)).unwrap();
}
