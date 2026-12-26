//! Drivers for the parts on the board of the LilyGO T-Deck Pro V1.1 (audio model), and the rules of its power supply.
//!
//! This crate knows about hardware on purpose: it is the one place where the facts of this board are written down.
//! It touches the hardware only through the `embedded-hal-async` and `embedded-io-async` traits.
//!
//! | Module | Part | Bus |
//! |---|---|---|
//! | [`keyboard`] | TCA8418 | I2C 0x34 |
//! | [`touch`] | CST328, or CST66xx/3530 | I2C 0x1A |
//! | [`charger`] | BQ25896 | I2C 0x6B |
//! | [`gauge`] | BQ27220 | I2C 0x55 |
//! | [`haptics`] | DRV2605 | I2C 0x5A |
//! | [`motion`] | BHI260AP | I2C 0x28 |
//! | [`gps`] | MIA-M10Q | UART, 38,400 baud |
//! | [`card`] | an SD card, read only | SPI |
//! | [`audio`] | PCM5102A | I2S only: rules, no driver |
//! | [`light`] | the two lights | pins only: logic |
//! | [`power`] | which part is on when | none: logic only |
//!
//! **Where the numbers come from.** Every number that matters has its source beside it, in these short forms:
//!
//! * *BQ25896 DS*: TI SLUSC76C. *BQ27220 DS*: TI SLUSCB7A. *BQ27220 TRM*: TI SLUUBD4A. *TCA8418 DS*: TI SCPS215G.
//!   *DRV2605 DS*: TI SLOS825E. *PCM5102A DS*: TI SLAS764 (read in its Chinese edition ZHCSA60C).
//! * *CST328 doc*: Hynitron's CST328 programming guide V2.2. *CST66xx doc*: Hynitron's CST66xx/3530 guide V1.01.
//! * *BHI260AP DS*: Bosch BST-BHI260AP-DS000-02, revision 1.1.
//! * *MIA DS*: u-blox UBX-22015849 R04. *MIA manual*: UBX-21028173 R03. *M10 interface*: UBX-21035062 R03.
//! * *Schematic*: LilyGO's drawing "H693 H779 T-DeckPro V1.1 25-09-15". *LilyGO code*: branch `v2` of
//!   `Xinyuan-LilyGO/T-Deck-Pro` at commit 02b3e82 (MIT).
//! * *ESP32-S3 DS*: Espressif's data sheet, version 2.2.
//! * *Guess*: nobody has measured it yet.
//!
//! **The I2C bus** has one owner per moment. Each driver takes its own handle to the shared bus. Every transfer has a
//! time limit ([`bus::TRANSFER_MS`]): a chip that holds the bus is reported, not waited for. When the limit passes, the
//! transfer's future is dropped, so the bus underneath must recover from that, as `esp-hal` does.
#![no_std]
#![forbid(unsafe_code)]

pub mod audio;
pub mod bus;
pub mod card;
pub mod charger;
pub mod gauge;
pub mod gps;
pub mod haptics;
pub mod keyboard;
pub mod light;
pub mod motion;
pub mod pins;
pub mod power;
pub mod touch;

pub use bus::Error;
