//! Driver for Semtech's SX1262 LoRa radio, written against the SX1261/2 data sheet, revision 2.2 (December 2024).
//!
//! **Receive-only is the normal state.** A new [`Radio`] cannot transmit. [`Radio::enable_transmit`] changes that and
//! asks for a region, the owner's word that an antenna is fitted, and the airtime already used. Below it, one private
//! function starts every transmission, and it always asks [`region`] and [`airtime`] first, so protocol code cannot go
//! around the limits. The chip's test modes (endless carrier and endless preamble) are left out for the same reason.
//!
//! Transactions on the shared SPI bus are short: the longest moves one packet of 255 bytes, 0.3 ms at 8 MHz. The bus is
//! free while the chip works.
#![no_std]

pub mod airtime;
mod driver;
pub mod lora;
pub mod region;

pub use airtime::{Airtime, Hold, Record};
pub use driver::{
    Board, Error, Health, Listen, MAX_PACKET, Pins, Radio, Received, SendError, Sent, Statistics, T_DECK_PRO, Tcxo,
};
pub use lora::{Bandwidth, Coding, Link, SYNC_PRIVATE, Spreading};
pub use region::{AntennaFitted, Region};
