//! Finding out what this unit is, without driving any pin whose meaning
//! depends on the answer.
use embedded_hal::i2c::I2c;
use esp_println::println;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Revision {
    V1_0,
    V1_1,
    Unknown,
}

const KNOWN: [(u8, &str); 8] = [
    (0x1a, "touch CST328/CST3530"),
    (0x20, "XL9555 (T-Deck Pro MAX)"),
    (0x23, "light LTR-553 (V1.0)"),
    (0x28, "motion BHI260AP"),
    (0x34, "keyboard TCA8418"),
    (0x55, "gauge BQ27220"),
    (0x5a, "haptic DRV2605 (V1.1)"),
    (0x6b, "charger BQ25896"),
];

fn answers(i2c: &mut impl I2c, address: u8) -> bool {
    i2c.read(address, &mut [0]).is_ok()
}

fn read<const N: usize>(i2c: &mut impl I2c, address: u8, register: u8) -> Option<[u8; N]> {
    let mut b = [0; N];
    i2c.write_read(address, &[register], &mut b).ok().map(|()| b)
}

/// List everything on the I2C bus.
pub fn scan(i2c: &mut impl I2c) {
    for a in 0x08..0x78 {
        if answers(i2c, a) {
            let name = KNOWN.iter().find(|k| k.0 == a).map_or("not expected", |k| k.1);
            println!("hand_i2c {a:#04x} {name}");
        }
    }
}

pub fn revision(i2c: &mut impl I2c) -> Revision {
    match (answers(i2c, 0x5a), answers(i2c, 0x23)) {
        (true, false) => Revision::V1_1,
        (false, true) => Revision::V1_0,
        _ => Revision::Unknown,
    }
}

/// Identity registers and battery readings.
pub fn chips(i2c: &mut impl I2c) {
    if let (Some([part]), Some([maker])) = (read(i2c, 0x23, 0x86), read(i2c, 0x23, 0x87)) {
        println!("hand_light part={part:#04x} maker={maker:#04x}");
    }
    if let Some([v]) = read(i2c, 0x28, 0x1c) {
        println!("hand_motion product={v:#04x}");
    }
    // Not the fault register behind these: it must be read alone.
    if let Some(r) = read::<12>(i2c, 0x6b, 0) {
        println!("hand_charger registers={r:02x?}");
    }
    let mut gauge = |command| read(i2c, 0x55, command).map(i16::from_le_bytes).unwrap_or(-1);
    let (temperature, millivolts, milliamps) = (gauge(0x06), gauge(0x08), gauge(0x0c));
    println!(
        "hand_gauge mV={millivolts} mA={milliamps} percent={} remaining_mAh={} full_mAh={} design_mAh={} decikelvin={temperature}",
        gauge(0x2c),
        gauge(0x10),
        gauge(0x12),
        gauge(0x3c)
    );
}
