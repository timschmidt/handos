//! Transfers on the shared I2C bus, with a time limit.
use embassy_futures::select::{Either, select};
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::i2c::I2c;

/// The longest a transfer may take, waiting for the shared bus included. The longest transfer of this crate, 66 bytes
/// for the motion sensor, takes 1.5 ms. The battery gauge may hold the clock for 4 ms (BQ27220 DS 7.3.1.4).
pub const TRANSFER_MS: u32 = 50;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error<E> {
    /// The bus reported this, mostly: nobody answered.
    Bus(E),
    /// The bus was held, or was busy, for longer than [`TRANSFER_MS`]; or a chip did not finish in time.
    Timeout,
    /// Something answers at the address, but it is not the expected chip.
    WrongChip,
    /// What was read fails its check, or cannot be true.
    Damaged,
    /// The chip did not take over what was written, or is not in the state this call needs.
    State,
    /// This crate does not do that. Nothing was written.
    Refused,
}

/// One chip on the bus.
pub(crate) struct Link<I, D> {
    i2c: I,
    pub(crate) delay: D,
    address: u8,
}

impl<I: I2c, D: DelayNs> Link<I, D> {
    pub(crate) fn new(i2c: I, delay: D, address: u8) -> Self {
        Self { i2c, delay, address }
    }

    pub(crate) async fn write(&mut self, out: &[u8]) -> Result<(), Error<I::Error>> {
        match select(self.i2c.write(self.address, out), self.delay.delay_ms(TRANSFER_MS)).await {
            Either::First(result) => result.map_err(Error::Bus),
            Either::Second(()) => Err(Error::Timeout),
        }
    }

    pub(crate) async fn read(&mut self, register: &[u8], data: &mut [u8]) -> Result<(), Error<I::Error>> {
        let transfer = self.i2c.write_read(self.address, register, data);
        match select(transfer, self.delay.delay_ms(TRANSFER_MS)).await {
            Either::First(result) => result.map_err(Error::Bus),
            Either::Second(()) => Err(Error::Timeout),
        }
    }

    /// Reads once more when the first try fails. Only for registers that may be read twice.
    pub(crate) async fn read_again(&mut self, register: &[u8], data: &mut [u8]) -> Result<(), Error<I::Error>> {
        match self.read(register, data).await {
            Ok(()) => Ok(()),
            Err(_) => self.read(register, data).await,
        }
    }

    pub(crate) async fn read_byte(&mut self, register: u8) -> Result<u8, Error<I::Error>> {
        let mut data = [0];
        self.read(&[register], &mut data).await?;
        Ok(data[0])
    }

    pub(crate) async fn write_byte(&mut self, register: u8, value: u8) -> Result<(), Error<I::Error>> {
        self.write(&[register, value]).await
    }
}
