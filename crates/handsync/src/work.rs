//! Long work here, while a device waits and a person looks on.
//!
//! A device hangs up when it has heard nothing for a minute, as after a cable
//! that was pulled. On a slow disk many files take longer than that. So it
//! hears a word now and then, but only after a piece of the work was done
//! ([`Work::step`]). There is no thread and no timer for it: a program that
//! was killed says nothing more, nor does one whose disk does not answer, and
//! the device finds out as early as before.

use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use hand_sync::Client;
use std::time::Duration;

/// The device hears something at most so often.
const EVERY: Duration = Duration::from_secs(1);
/// And the person.
const SHOW: Duration = Duration::from_millis(100);

/// Shows what is being done, and how much of how many; 0 if nobody knows how
/// many there are. Without words: that is over.
pub type Tell = fn(what: &str, done: usize, all: usize);

/// By a clock that never goes back.
fn now() -> Duration {
    #[cfg(test)]
    return crate::disk::cut::clock();
    #[cfg(not(test))]
    {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        START.get_or_init(std::time::Instant::now).elapsed()
    }
}

/// How far something is, for the person.
pub struct Progress {
    tell: Option<Tell>,
    what: &'static str,
    done: usize,
    all: usize,
    told: Duration,
}

impl Progress {
    pub fn new(tell: Option<Tell>, what: &'static str, all: usize) -> Self {
        let p = Progress { tell, what, done: 0, all, told: now() };
        p.show();
        p
    }

    fn show(&self) {
        if let Some(tell) = self.tell {
            tell(self.what, self.done, self.all);
        }
    }

    pub fn step(&mut self) {
        self.done += 1;
        if now() - self.told >= SHOW {
            self.told = now();
            self.show();
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        if let Some(tell) = self.tell {
            tell("", 0, 0);
        }
    }
}

/// Work in the middle of a session in which nothing is being asked.
pub struct Work<'a, 'm, S> {
    device: Option<&'a mut Client<'m, S>>,
    said: Duration,
    progress: Progress,
}

impl<'a, 'm, S: Read + Write> Work<'a, 'm, S> {
    pub fn new(device: &'a mut Client<'m, S>, tell: Option<Tell>, what: &'static str, all: usize) -> Self {
        Work { device: Some(device), said: now(), progress: Progress::new(tell, what, all) }
    }

    /// A piece of it is done. If the device is gone the work goes on: the next
    /// sync will not have to do it again, and whoever asks the device
    /// something next finds out.
    pub async fn step(&mut self) {
        self.progress.step();
        if let Some(device) = &mut self.device
            && now() - self.said >= EVERY
        {
            self.said = now();
            if device.still_here().await.is_err() {
                self.device = None;
            }
        }
    }
}

impl Work<'_, '_, Nobody> {
    /// Without a device.
    pub fn alone(tell: Option<Tell>, what: &'static str, all: usize) -> Self {
        Work { device: None, said: now(), progress: Progress::new(tell, what, all) }
    }
}

/// The line to a device that there is not.
pub enum Nobody {}

impl ErrorType for Nobody {
    type Error = ErrorKind;
}

impl Read for Nobody {
    async fn read(&mut self, _: &mut [u8]) -> Result<usize, ErrorKind> {
        match *self {}
    }
}

impl Write for Nobody {
    async fn write(&mut self, _: &[u8]) -> Result<usize, ErrorKind> {
        match *self {}
    }

    async fn flush(&mut self) -> Result<(), ErrorKind> {
        match *self {}
    }
}
