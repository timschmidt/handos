//! A serial port as the firmware has it, console and all, in place of a USB
//! cable.
#![allow(dead_code, reason = "each test uses a part")]

use embassy_futures::select::{Either, select};
use embassy_time::Timer;
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use hand_system::port::{Outside, Port};
use std::os::fd::AsRawFd;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Anything that says "not now" instead of waiting.
struct Way<T>(T);

impl<T> ErrorType for Way<T> {
    type Error = ErrorKind;
}

async fn when_ready(mut f: impl FnMut() -> std::io::Result<usize>) -> Result<usize, ErrorKind> {
    use std::io::ErrorKind::{Interrupted, TimedOut, WouldBlock};
    loop {
        match f() {
            Err(e) if matches!(e.kind(), WouldBlock | TimedOut | Interrupted) => Timer::after_millis(1).await,
            r => return r.map_err(|_| ErrorKind::Other),
        }
    }
}

impl<T: std::io::Read> Read for Way<T> {
    async fn read(&mut self, to: &mut [u8]) -> Result<usize, ErrorKind> {
        when_ready(|| self.0.read(to)).await
    }
}

impl<T: std::io::Write> Write for Way<T> {
    async fn write(&mut self, bytes: &[u8]) -> Result<usize, ErrorKind> {
        when_ready(|| self.0.write(bytes)).await
    }
    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

/// What the console was told to do, and a way to print.
pub struct Console {
    commands: Arc<Mutex<Vec<String>>>,
    out: serial2::SerialPort,
}

impl Console {
    pub fn print(&self, line: &str) {
        self.out.write_all(format!("{line}\r\n").as_bytes()).unwrap();
    }
    pub fn take(&self) -> Option<String> {
        self.commands.lock().unwrap().pop()
    }
}

struct Heard(Arc<Mutex<Vec<String>>>);

impl Outside for Heard {
    async fn command(&mut self, line: &str) {
        self.0.lock().unwrap().push(line.into());
    }
    fn speak(&mut self, _: bool) {}
    fn serves(&self) -> bool {
        true
    }
    fn is_connected(&mut self) -> bool {
        true
    }
}

pub struct Plug {
    /// `/dev/pts/...`
    pub name: String,
    pub commands: Arc<Mutex<Vec<String>>>,
    /// The computer's end, for what is not the tool.
    pub typed: serial2::SerialPort,
    pub port: &'static Port,
}

/// `work` has the sessions. It ends with the test.
pub fn plug(work: impl AsyncFnOnce(&'static Port, Console) + Send + 'static) -> Plug {
    let (mut ours, theirs) = serial2::SerialPort::pair().unwrap();
    let mut raw = theirs.get_configuration().unwrap();
    raw.set_raw();
    theirs.set_configuration(&raw).unwrap();
    ours.set_read_timeout(Duration::ZERO).unwrap();
    ours.set_write_timeout(Duration::ZERO).unwrap();
    let name = std::fs::read_link(format!("/proc/self/fd/{}", theirs.as_raw_fd())).unwrap();
    let (port, commands): (&'static Port, Arc<_>) = (Box::leak(Box::new(Port::new())), Arc::default());
    let console = Console { commands: Arc::clone(&commands), out: ours.try_clone().unwrap() };
    let mut heard = Heard(Arc::clone(&commands));
    std::thread::spawn(move || {
        let tx = Way(ours.try_clone().unwrap());
        embassy_futures::block_on(select(port.keep(Way(ours), tx, &mut heard), work(port, console)));
    });
    Plug { name: name.to_str().unwrap().into(), commands, typed: theirs, port }
}

/// Carries each session to a device that listens at a network address.
pub fn to_net(device: String) -> impl AsyncFnOnce(&'static Port, Console) + Send + 'static {
    async move |port, _| {
        loop {
            let mut line = port.computer(|| false).await;
            let net = std::net::TcpStream::connect(&device).unwrap();
            net.set_nonblocking(true).unwrap();
            let (mut to, mut from) = (Way(net.try_clone().unwrap()), Way(net));
            let (mut a, mut b) = ([0; 700], [0; 700]);
            // Both ways, until one of the ends is gone.
            loop {
                let ok = match select(line.read(&mut a), from.read(&mut b)).await {
                    Either::First(Ok(n)) if n > 0 => to.write_all(&a[..n]).await.is_ok(),
                    Either::Second(Ok(n)) if n > 0 => line.write_all(&b[..n]).await.is_ok(),
                    _ => false,
                };
                if !ok {
                    break;
                }
            }
        }
    }
}
