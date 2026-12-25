//! The USB port of a release: closed, but for installing.
//!
//! The chip's USB unit is also a debugger's way to the processor: a cable and
//! a program are enough to read and change the memory of the running device
//! (Technical Reference Manual 1.8, 33.1 and 33.3.5). It can also restart the
//! device, with its memory as it was, into the chip's loader. A program can
//! cut the way to the processor and take the device off the bus, for as long
//! as it runs. What it cannot do is to close the port before it starts, or to
//! keep the loader from being entered with the side key held during a reset:
//! only fuses do that, and nothing here ever writes one.
//!
//! Not in the builds for the bench, which could not be reached any more.
use esp_hal::peripherals::USB_DEVICE;

/// First of all at the start.
pub fn close() {
    USB_DEVICE::regs().conf0().modify(|_, w| {
        // The debugger's lines now end at pins that nobody has chosen.
        w.usb_jtag_bridge_en().set_bit();
        // Without a pull-up no computer sees that there is a device.
        w.pad_pull_override().set_bit();
        w.dp_pullup().clear_bit();
        w.dm_pullup().clear_bit();
        w.dp_pulldown().clear_bit();
        w.dm_pulldown().clear_bit();
        w.usb_pad_enable().clear_bit()
    });
}

/// As after a reset, for the loader. Nobody works with the device any more.
pub fn open() {
    USB_DEVICE::regs().conf0().reset();
}
