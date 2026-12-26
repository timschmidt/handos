//! The way to the device: a serial port, or a network address.

use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use std::io;
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// Until the device says anything at all.
const FIRST: Duration = Duration::from_secs(20);
/// Later it may be waiting for its owner.
const LATER: Duration = Duration::from_secs(180);
const STEP: Duration = Duration::from_millis(200);
/// For all of it. The device ends a session after an hour by itself; what
/// goes on sending after that is something else.
const LONGEST: Duration = Duration::from_secs(70 * 60);

enum Way {
    Serial(serial2::SerialPort),
    Net(TcpStream),
}

pub struct Port {
    way: Way,
    heard: bool,
    end: Instant,
    /// Called once when an answer takes long.
    waiting: Option<fn()>,
}

fn is_net(name: &str) -> bool {
    !name.contains('/') && name.contains(':')
}

impl Port {
    /// `/dev/tty...`, or `host:port`. `waiting` is called once if the device
    /// seems to wait for its owner.
    pub fn open(name: &str, waiting: fn()) -> io::Result<Self> {
        let way = if is_net(name) {
            let s = TcpStream::connect(name)?;
            s.set_nodelay(true)?;
            s.set_read_timeout(Some(STEP))?;
            s.set_write_timeout(Some(FIRST))?;
            Way::Net(s)
        } else {
            // The speed means nothing over USB.
            Way::Serial(serial2::SerialPort::open(name, 115_200)?)
        };
        Port::with(way, waiting)
    }

    fn with(mut way: Way, waiting: fn()) -> io::Result<Self> {
        if let Way::Serial(s) = &mut way {
            s.set_read_timeout(STEP)?;
            s.set_write_timeout(FIRST)?;
            s.discard_input_buffer()?;
        }
        let mut p = Port { way, heard: false, end: Instant::now() + LONGEST, waiting: Some(waiting) };
        if matches!(p.way, Way::Serial(_)) {
            // The console hands the port over at this word. What it says is
            // no frame, and is passed over.
            p.send(b"\nsync\n")?;
        }
        Ok(p)
    }

    #[cfg(test)]
    pub fn of(s: serial2::SerialPort) -> io::Result<Self> {
        Port::with(Way::Serial(s), || ())
    }

    /// The device's end, which says nothing by itself.
    #[cfg(test)]
    pub fn quiet(mut s: serial2::SerialPort) -> io::Result<Self> {
        s.set_read_timeout(STEP)?;
        Ok(Port { way: Way::Serial(s), heard: false, end: Instant::now() + LONGEST, waiting: None })
    }

    #[cfg(test)]
    pub fn ends_after(self, time: Duration) -> Self {
        Port { end: Instant::now() + time, ..self }
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut self.way {
            Way::Serial(s) => s.write(bytes),
            Way::Net(s) => io::Write::write(s, bytes),
        }
    }

    fn receive(&mut self, to: &mut [u8]) -> io::Result<usize> {
        match &mut self.way {
            Way::Serial(s) => s.read(to),
            Way::Net(s) => io::Read::read(s, to),
        }
    }
}

fn is_slow(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
}

impl ErrorType for Port {
    type Error = ErrorKind;
}

// There is only one thing to wait for, so these simply block.
impl Read for Port {
    async fn read(&mut self, to: &mut [u8]) -> Result<usize, ErrorKind> {
        let begun = Instant::now();
        loop {
            if Instant::now() > self.end {
                return Err(ErrorKind::TimedOut);
            }
            match self.receive(to) {
                Ok(n) => {
                    self.heard |= n > 0;
                    return Ok(n);
                }
                Err(e) if !is_slow(&e) => return Err(ErrorKind::Other),
                Err(_) if begun.elapsed() > if self.heard { LATER } else { FIRST } => return Err(ErrorKind::TimedOut),
                Err(_) if self.heard && begun.elapsed() > 5 * STEP => {
                    if let Some(tell) = self.waiting.take() {
                        tell();
                    }
                }
                Err(_) => {}
            }
        }
    }
}

impl Write for Port {
    async fn write(&mut self, bytes: &[u8]) -> Result<usize, ErrorKind> {
        loop {
            match self.send(bytes) {
                Ok(0) if !bytes.is_empty() => return Err(ErrorKind::WriteZero),
                Ok(n) => return Ok(n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Err(ErrorKind::Other),
            }
        }
    }

    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}
