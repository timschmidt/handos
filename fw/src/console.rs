//! Command lines from the USB serial port.
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::Timer;
use esp_hal::{Blocking, usb::usb_serial_jtag::UsbSerialJtagRx};

pub static LINES: Channel<CriticalSectionRawMutex, Line, 4> = Channel::new();

pub struct Line {
    bytes: [u8; 64],
    len: usize,
}

impl Line {
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

#[embassy_executor::task]
pub async fn read(mut rx: UsbSerialJtagRx<'static, Blocking>) {
    let mut line = Line { bytes: [0; 64], len: 0 };
    loop {
        let mut b = [0];
        while rx.read_buffered(&mut b).is_ok_and(|n| n > 0) {
            let b = b[0];
            if matches!(b, b'\n' | b'\r') {
                if line.len > 0 {
                    LINES.send(core::mem::replace(&mut line, Line { bytes: [0; 64], len: 0 })).await;
                }
            } else if line.len < line.bytes.len() {
                line.bytes[line.len] = b;
                line.len += 1;
            }
        }
        Timer::after_millis(5).await;
    }
}
