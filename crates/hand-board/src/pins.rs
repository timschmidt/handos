//! Which pin of the ESP32-S3 goes where, on board revision V1.1 (Schematic).
//!
//! **Not valid for V1.0:** there pin 45 resets the touch controller and pin 38 switches a 1.8 V supply. The
//! revisions are told apart by the haptic driver at I2C 0x5A, which only V1.1 has. Do not look for it within
//! [`crate::touch::QUIET_MS`] after a reset of the touch controller, whose loader may answer at the same address.

/// The I2C bus. Its pull-ups are 2.2 kOhm.
pub const I2C_SDA: u8 = 13;
pub const I2C_SCL: u8 = 14;
/// All six chips allow 400 kHz.
pub const I2C_HZ: u32 = 400_000;

pub const TOUCH_INT: u8 = 12;
pub const TOUCH_RESET: u8 = 38;
pub const KEYBOARD_INT: u8 = 15;
pub const KEYBOARD_LIGHT: u8 = 42;
/// The sensor drives this line to 1.8 V only, see [`crate::motion`].
pub const MOTION_INT: u8 = 21;
pub const HAPTICS_ENABLE: u8 = 2;
/// The key marked BOOT. Low while pressed.
pub const SIDE_KEY: u8 = 0;

pub const SCREEN_LIGHT: u8 = 45;
pub const SCREEN_RESET: u8 = 16;

pub const GPS_POWER: u8 = 39;
/// Into the ESP32, from the receiver's TX.
pub const GPS_RX: u8 = 44;
/// Out of the ESP32, to the receiver's RX.
pub const GPS_TX: u8 = 43;
pub const GPS_PULSE: u8 = 1;

pub const LORA_POWER: u8 = 46;
/// The 4.2 V converter of the audio board (and of the modem on the other model). It is fed by the battery directly.
pub const AUDIO_POWER: u8 = 41;
pub const I2S_BCLK: u8 = 7;
pub const I2S_DATA: u8 = 8;
pub const I2S_LRCK: u8 = 9;
/// On the 4G model a modem has these instead, through a level shifter (schematic of V1.1): it rings by pulling the first
/// low, sleeps while the second is high, and starts anew while the third is low, which goes to it directly and which it
/// holds at 1.8 V itself. Its supply is [`AUDIO_POWER`].
pub const MODEM_RING: u8 = I2S_BCLK;
pub const MODEM_SLEEP: u8 = I2S_DATA;
pub const MODEM_RESET: u8 = I2S_LRCK;
/// Through a transistor: high is the pressed key.
pub const MODEM_KEY: u8 = 40;
/// Out of the ESP32, to the modem's RXD, and back.
pub const MODEM_TX: u8 = 10;
pub const MODEM_RX: u8 = 11;
/// The microphone (LilyGO code).
pub const MIC_DATA: u8 = 17;
pub const MIC_CLOCK: u8 = 18;
