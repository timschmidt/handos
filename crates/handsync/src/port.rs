//! The way to the device: a serial port, or a network address.

use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use hand_sync::port::{Ear, LEN, Number, Word, number, word};
use std::io;
use std::net::TcpStream;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Until the device says anything at all.
const FIRST: Duration = Duration::from_secs(20);
/// Until a serial port is ours. A device can wait up to a minute for a program
/// that was killed.
const READY: Duration = Duration::from_secs(70);
/// After that long without a word the person hears why.
const QUIET: Duration = Duration::from_secs(3);
const NO_ANSWER: &str = "No answer from the device yet. If a transfer broke off, it may still be waiting for that one: \
                         up to a minute. Else look whether it is switched on.";
/// Later it may be waiting for its owner.
const LATER: Duration = Duration::from_secs(180);
/// And before it asks it may have to look for files on a slow card. So long for
/// each, which is a guess.
const NAME: Duration = Duration::from_secs(1);
/// So long may the device take nothing of what is sent: it may be waiting for
/// its card. It waits as long for us.
const TAKES: Duration = Duration::from_secs(60);
/// The device may be starting, or have missed it.
const AGAIN: Duration = Duration::from_secs(1);
const STEP: Duration = Duration::from_millis(200);
/// For all of it. The device ends a session after an hour by itself; what
/// goes on sending after that is something else.
const LONGEST: Duration = Duration::from_secs(70 * 60);

/// Where Linux names the serial ports by what is plugged in, and the beginning
/// of what it calls the USB unit in the chip of the device.
const BY_ID: &str = "/dev/serial/by-id";
const DEVICE: &str = "usb-Espressif_USB_JTAG_serial_debug_unit";

enum Way {
    Serial(serial2::SerialPort),
    Net(TcpStream),
}

pub struct Port {
    way: Way,
    heard: bool,
    /// For an answer, once there was one.
    longest: Duration,
    end: Instant,
    /// Called once when an answer takes long.
    waiting: Option<fn()>,
    /// The session's number on a serial port, which the device shares with its
    /// console, and an ear for its words.
    number: Option<(Number, Ear)>,
    /// The device has said that it is over.
    over: bool,
}

fn is_net(name: &str) -> bool {
    !name.contains('/') && name.contains(':')
}

/// The ports of devices that are plugged in, as far as the system names them
/// by what they are. Only looks: no port is opened for it.
fn devices(by_id: &Path) -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(by_id) else { return Vec::new() };
    let ours = dir.flatten().filter(|e| e.file_name().to_string_lossy().starts_with(DEVICE));
    // The name behind the link, as the other one has the device's number in it.
    let names = ours.filter_map(|e| std::fs::canonicalize(e.path()).ok()?.to_str().map(str::to_owned));
    let mut names: Vec<_> = names.collect();
    names.sort();
    names.dedup();
    names
}

/// The port of the only device there is.
///
/// # Errors
/// If there is none, or more than one: which are there.
pub fn only_one() -> io::Result<String> {
    only_of(devices(Path::new(BY_ID)))
}

fn only_of(mut all: Vec<String>) -> io::Result<String> {
    match all.len() {
        1 => Ok(all.remove(0)),
        0 => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "No device found on USB. Is it switched on, and Settings, Computers open on it? Else name its port.",
        )),
        _ => Err(io::Error::other(format!("There are several devices: name the port of one. {}", all.join(" ")))),
    }
}

impl Port {
    /// `/dev/tty...`, or `host:port`. `waiting` is called once if the device
    /// seems to wait for its owner.
    ///
    /// Opening and closing a serial port must not restart the device: its chip
    /// does so when RTS is on while DTR is off. Linux sets both at once when a
    /// port is opened, and takes both back at once when it is closed. So
    /// nothing here may ever set one of them, and nothing resets USB.
    ///
    /// # Errors
    /// If the port cannot be opened, or if no device answers.
    pub fn open(name: &str, waiting: fn()) -> io::Result<Self> {
        if is_net(name) {
            let s = TcpStream::connect(name)?;
            s.set_nodelay(true)?;
            s.set_read_timeout(Some(STEP))?;
            s.set_write_timeout(Some(TAKES))?;
            return Ok(Port::with(Way::Net(s), Some(waiting)));
        }
        // The system can take for ever, for example if an earlier program has
        // left something in the port that no device takes.
        let (tell, told) = mpsc::channel();
        let path = name.to_owned();
        // The speed means nothing over USB.
        std::thread::spawn(move || tell.send(serial2::SerialPort::open(path, 115_200)));
        let late = || io::Error::new(io::ErrorKind::TimedOut, "the port does not open; unplug the device once");
        let start = Instant::now();
        let port = match told.recv_timeout(QUIET) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                eprintln!("{NO_ANSWER}");
                told.recv_timeout(READY - QUIET)
            }
            r => r,
        };
        let port = port.map_err(|_| late())??;
        let said = start.elapsed() >= QUIET;
        let mut random = [0; 4];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        Port::call(port, Some(waiting), random, READY, (!said).then_some(|| eprintln!("{NO_ANSWER}")))
    }

    fn with(way: Way, waiting: Option<fn()>) -> Self {
        Port { way, heard: false, longest: LATER, end: Instant::now() + LONGEST, waiting, number: None, over: false }
    }

    /// The device has to look for so many files before it can answer.
    #[must_use]
    pub fn for_names(mut self, names: usize) -> Self {
        self.longest = LATER + NAME * u32::try_from(names).unwrap_or(u32::MAX).min(LONGEST.as_secs() as u32);
        self
    }

    /// Has the console hand over the port: `hand_sync::port`.
    /// `quiet` is called once if that takes long.
    fn call(
        mut s: serial2::SerialPort,
        waiting: Option<fn()>,
        random: [u8; 4],
        most: Duration,
        mut quiet: Option<fn()>,
    ) -> io::Result<Self> {
        s.set_read_timeout(STEP)?;
        // The device may take nothing for a while.
        s.set_write_timeout(STEP)?;
        s.discard_input_buffer()?;
        let mut p = Port::with(Way::Serial(s), waiting);
        let ours = number(random);
        let (start, mut asked) = (Instant::now(), None::<Instant>);
        let mut ear = Ear::default();
        let mut b = [0; 256];
        while start.elapsed() < most {
            if start.elapsed() >= QUIET
                && let Some(tell) = quiet.take()
            {
                tell();
            }
            if asked.is_none_or(|t| t.elapsed() >= AGAIN) {
                match p.send_all(&word(Word::Asks, &ours)) {
                    // Half a word means nothing, and the next one is whole.
                    Err(e) if !is_slow(&e) => return Err(e),
                    _ => asked = Some(Instant::now()),
                }
            }
            let n = match p.receive(&mut b) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => n,
                Err(e) if is_slow(&e) => continue,
                Err(e) => return Err(e),
            };
            // After the right word nothing but a new line comes before we say
            // something.
            match b[..n].iter().filter_map(|b| ear.hear(*b)).find(|h| h.1 == ours) {
                Some((Word::Ready, _)) => {
                    if let Way::Serial(s) = &mut p.way {
                        s.set_write_timeout(TAKES)?;
                    }
                    p.number = Some((ours, Ear::default()));
                    return Ok(p);
                }
                Some((Word::No, _)) => {
                    let why = "the device does not sync now; try again in a moment, or restart it";
                    return Err(io::Error::new(io::ErrorKind::ConnectionRefused, why));
                }
                _ => {}
            }
        }
        let why = "the device did not answer. Is it switched on, and is this its port? Close other programs that use \
                   the port. Unlock the device and open Settings, Computers there: some versions listen only then";
        Err(io::Error::new(io::ErrorKind::TimedOut, why))
    }

    #[cfg(test)]
    pub fn of(s: serial2::SerialPort) -> io::Result<Self> {
        Port::call(s, None, [1, 2, 3, 4], Duration::from_secs(3), None)
    }

    /// The device's end, which says nothing by itself.
    #[cfg(test)]
    pub fn quiet(mut s: serial2::SerialPort) -> io::Result<Self> {
        s.set_read_timeout(STEP)?;
        Ok(Port::with(Way::Serial(s), None))
    }

    #[cfg(test)]
    pub fn ends_after(mut self, time: Duration) -> Self {
        self.end = Instant::now() + time;
        self
    }

    fn send_all(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            match self.send(bytes) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => bytes = &bytes[n..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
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

impl Drop for Port {
    /// The device need not find out by itself that nobody is there any more.
    fn drop(&mut self) {
        if let (Some((number, _)), false) = (self.number.take(), self.over) {
            if let Way::Serial(s) = &mut self.way {
                _ = s.set_write_timeout(STEP);
            }
            _ = self.send_all(&word(Word::End, &number));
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
            if self.over {
                return Err(ErrorKind::ConnectionReset);
            }
            if Instant::now() > self.end {
                return Err(ErrorKind::TimedOut);
            }
            match self.receive(to) {
                Ok(n) => {
                    self.heard |= n > 0;
                    let Some((ours, ear)) = &mut self.number else { return Ok(n) };
                    let end = to[..n].iter().position(|b| ear.hear(*b) == Some((Word::End, *ours)));
                    let Some(end) = end else { return Ok(n) };
                    self.over = true;
                    // The last answer still counts, if it lies before the word.
                    let before = (end + 1).saturating_sub(LEN);
                    if before > 0 {
                        return Ok(before);
                    }
                }
                Err(e) if !is_slow(&e) => return Err(ErrorKind::Other),
                Err(_) if begun.elapsed() > if self.heard { self.longest } else { FIRST } => {
                    return Err(ErrorKind::TimedOut);
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    use hand_testkit::Scratch;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn the_only_device() {
        let dir = Scratch::new("by-id");
        let by_id = dir.join("by-id");
        assert!(devices(&by_id).is_empty());
        std::fs::create_dir(&by_id).unwrap();
        let plug = |tty: &str, name: &str| {
            let tty = dir.join(tty);
            std::fs::write(&tty, "").unwrap();
            std::os::unix::fs::symlink(&tty, by_id.join(name)).unwrap();
            std::fs::canonicalize(tty).unwrap().to_str().unwrap().to_owned()
        };
        plug("ttyUSB0", "usb-Somebody_Else_1234-if00");
        // One whose device has just gone.
        std::os::unix::fs::symlink(dir.join("ttyACM7"), by_id.join(format!("{DEVICE}_07-if00"))).unwrap();
        assert_eq!(only_of(devices(&by_id)).unwrap_err().kind(), io::ErrorKind::NotFound);
        let one = plug("ttyACM0", &format!("{DEVICE}_01-if00"));
        assert_eq!(only_of(devices(&by_id)).unwrap(), one);
        let two = plug("ttyACM1", &format!("{DEVICE}_02-if00"));
        let e = only_of(devices(&by_id)).unwrap_err().to_string();
        assert!(e.ends_with(&format!("{one} {two}")), "{e}");
    }

    /// What the other end says to the first call, and what comes of it.
    fn answered(with: impl FnOnce(&[u8], &serial2::SerialPort) + Send + 'static) -> (io::Result<Port>, Vec<u8>) {
        let (ours, theirs) = serial2::SerialPort::pair().unwrap();
        let device = std::thread::spawn(move || {
            let mut b = [0; LEN];
            theirs.read_exact(&mut b).unwrap();
            with(&b, &theirs);
            // What else comes, until nothing does.
            let mut theirs = theirs;
            theirs.set_read_timeout(AGAIN * 2).unwrap();
            let mut rest = Vec::new();
            while theirs.read_exact(&mut b[..1]).is_ok() {
                rest.push(b[0]);
            }
            rest
        });
        (Port::of(ours), device.join().unwrap())
    }

    #[test]
    fn a_device_that_says_no() {
        let ours = number([1, 2, 3, 4]);
        let (port, _) = answered(move |asked, s| {
            assert_eq!(asked, word(Word::Asks, &ours));
            // Of an earlier session, and text around.
            let all = [&word(Word::Ready, b"00000000")[..], b"hand_ok\n", &word(Word::No, &ours), b"\n"].concat();
            s.write_all(&all).unwrap();
        });
        assert_eq!(port.err().unwrap().kind(), io::ErrorKind::ConnectionRefused);
    }

    /// It takes nothing for a while and says nothing, as after a program that
    /// was killed: the person hears of it, and it goes on by itself.
    #[test]
    fn a_device_that_still_waits() {
        static TOLD: AtomicU32 = AtomicU32::new(0);
        let (ours, theirs) = serial2::SerialPort::pair().unwrap();
        let n = number([1, 2, 3, 4]);
        let device = std::thread::spawn(move || {
            std::thread::sleep(QUIET + Duration::from_secs(2));
            let told = TOLD.load(Ordering::SeqCst);
            // Whatever has gathered; then the next one is answered.
            let (mut ear, mut b) = (Ear::default(), [0; 1]);
            loop {
                theirs.read_exact(&mut b).unwrap();
                if ear.hear(b[0]) == Some((Word::Asks, n)) {
                    break theirs.write_all(&word(Word::Ready, &n)).unwrap();
                }
            }
            (told, theirs)
        });
        let tell = || _ = TOLD.fetch_add(1, Ordering::SeqCst);
        let port = Port::call(ours, None, [1, 2, 3, 4], Duration::from_secs(60), Some(tell));
        let (told, _theirs) = device.join().unwrap();
        assert!(port.is_ok() && told == 1 && TOLD.load(Ordering::SeqCst) == 1);
    }

    /// It asks again, and gives up some time.
    #[test]
    fn a_device_that_knows_no_sync() {
        let (port, rest) = answered(|_, s| s.write_all(b"hand_error unknown command\n").unwrap());
        assert_eq!(port.err().unwrap().kind(), io::ErrorKind::TimedOut);
        assert!(rest.len() >= LEN && rest.chunks(LEN).all(|w| w == word(Word::Asks, &number([1, 2, 3, 4]))));
    }
}
