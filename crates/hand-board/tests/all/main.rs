//! The drivers against simulated chips, and the parsers against damaged data.
mod card;
mod charger;
mod gauge;
mod gps;
mod haptics;
mod keyboard;
mod light;
mod motion;
mod power;
mod sim;
mod together;
mod touch;

use embassy_futures::block_on;
