//! A shell of the PC behind the terminal, for whoever asks for it.

use crate::card::Card;
use crate::local::Local;
use hand_fs::Volume;
use pty_process::Size;
use pty_process::blocking::{Command, Pty, open};
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::process::Child;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// A running program and its terminal line. It ends with this value.
pub struct Shell {
    pty: Pty,
    child: Child,
    output: Receiver<Vec<u8>>,
}

fn size((columns, rows): (usize, usize)) -> Size {
    Size::new(rows as u16, columns as u16)
}

impl Shell {
    /// Starts `program` in a terminal of so many columns and rows.
    ///
    /// # Errors
    /// Why it did not start.
    pub fn start(program: &OsStr, columns_rows: (usize, usize)) -> Result<Self, pty_process::Error> {
        let (pty, pts) = open()?;
        pty.resize(size(columns_rows))?;
        let child = Command::new(program).env("TERM", hand_term::TERM).env_remove("COLORTERM").spawn(pts)?;
        let mut from = std::fs::File::from(std::os::fd::AsFd::as_fd(&pty).try_clone_to_owned()?);
        let (send, output) = channel();
        // It ends with the program, when the line breaks.
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = from.read(&mut buf) {
                if send.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Ok(Self { pty, child, output })
    }
}

impl Local for Shell {
    fn read(&mut self) -> Option<Vec<u8>> {
        match self.output.try_recv() {
            Ok(b) => Some(b),
            Err(TryRecvError::Empty) => Some(Vec::new()),
            Err(TryRecvError::Disconnected) => None,
        }
    }

    fn write(&mut self, bytes: &[u8], _: Option<&mut Volume<'static, Card>>) {
        _ = self.pty.write_all(bytes);
    }

    fn resize(&mut self, columns_rows: (usize, usize)) {
        _ = self.pty.resize(size(columns_rows));
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        // Only this one, which was started here.
        _ = self.child.kill();
        _ = self.child.wait();
    }
}
