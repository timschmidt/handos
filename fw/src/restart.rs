//! Restarts that somebody wants.
use crate::{charge, dog, last, trial};
use esp_hal::{
    efuse::{DIS_DOWNLOAD_MODE, DIS_FORCE_DOWNLOAD, DIS_USB_SERIAL_JTAG_DOWNLOAD_MODE, read_bit},
    peripherals::LPWR,
    system::software_reset,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Again,
    /// Into the chip's own loader, which takes a new firmware over USB.
    Install,
}

pub fn now() -> ! {
    last::on_purpose();
    crate::live::carry();
    #[cfg(feature = "card-reader")]
    crate::reader::fall();
    software_reset()
}

/// Restarts, or says why not.
pub async fn go(how: How) -> &'static str {
    if how == How::Again {
        trial::pardon().await;
        now();
    }
    if let Err(why) = can(how) {
        return why;
    }
    critical_section::with(|_| {
        // It would go on counting there, and restart in the middle of it.
        dog::let_go(true);
        #[cfg(feature = "release")]
        crate::cable::open();
        force_download(true);
        now()
    })
}

/// Whether [`go`] would do it now, or why not.
pub fn can(how: How) -> Result<(), &'static str> {
    if how == How::Again {
        return Ok(());
    }
    // Only read: nothing here ever writes a fuse.
    if [DIS_FORCE_DOWNLOAD, DIS_DOWNLOAD_MODE, DIS_USB_SERIAL_JTAG_DOWNLOAD_MODE].into_iter().any(read_bit) {
        return Err("A fuse forbids installing");
    }
    // Nobody watches the charger meanwhile, so it must have been left safe.
    charge::state()
}

/// The next software reset leads into the loader, and so does each one after
/// it until this is taken back: a reset of this kind leaves the register
/// alone. (Technical Reference Manual 1.8, 8.2 and 7.1.)
fn force_download(on: bool) {
    LPWR::regs().option1().modify(|_, w| w.force_download_boot().bit(on));
}

/// Once at each start.
pub fn forget_download() {
    force_download(false);
}
