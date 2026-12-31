//! The SIMCom A7682E on a UART: calls, text messages, SIM and registration.
//!
//! [`Modem::run`] is one task that has the modem's pins and its UART for good. It asks its [`Owner`] what is wanted and
//! tells what happens; nothing else speaks to the modem.
//!
//! **Nothing is on the air before the owner wants it.** The modem looks for a network by itself as soon as it has
//! power: `AT+CFUN` is full after every start and the setting is not kept (\[AT\] 3.2.1). Flight mode could only be
//! asked for after that. So the modem has no power, and its key is not touched, while [`Owner::wanted`] is false.
//!
//! **What the modem says is outside data**: lines may be cut, missing, mixed with others or nonsense, and it may start
//! anew at any moment. Whatever matters is asked for again and not only awaited.
//!
//! Sources, as they are named in the code:
//! - \[AT\]: SIMCom, A76XX Series AT Command Manual V1.12
//! - \[HD\]: SIMCom, A7682E Hardware Design V1.05
//! - 3GPP TS 23.038 (alphabets), 23.040 (messages), 27.005 and 27.007 (commands)
//!
//! "Guess" marks what no document says and no device has shown.

#![no_std]
#![forbid(unsafe_code)]

pub mod gsm;
pub mod lines;
pub mod modem;
mod parts;
pub mod pdu;

pub use modem::{
    Body, Call, Clock, Ended, Fate, How, Modem, Order, Owner, Phase, Pins, Radio, SEND, Work, is_number, seconds,
};

/// A text of fixed size.
pub type Name<const N: usize> = heapless::String<N>;

/// A phone number, or the name that a sender has instead of one.
pub type Who = Name<32>;
