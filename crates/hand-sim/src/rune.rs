//! Programs in Rune. The engine needs another compiler than HandOS, so it is
//! a process of its own, `hand-rune --serve`; this brings the messages of the
//! link to it and back, as shared memory does on the device.

use crate::machine::{Machine, keep};
use hand_apps::bench::Memory;
use hand_apps::fake::rune::Desk;
use hand_apps::strings::EN;
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::link::{Link, LinkError};
use hand_rune_abi::msg::MESSAGE_MAX;
use hand_rune_abi::package::{self, Package};
use hand_system::rune::Arrival;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

/// Frames that are words of the link, not messages.
const STOP: u16 = 0xFFF0;
const GO_ON: u16 = 0xFFF1;
const CLOCK: u16 = 0xFFF2;

type Frame = (u16, Vec<u8>);

/// A desk with the invented Rune, for the packet's scenes.
#[must_use]
pub fn invented() -> Option<&'static mut Desk> {
    let memory = keep(Memory::new).ok()?;
    keep(|| Desk::new(memory)).ok()?.as_mut()
}

/// The running engine and the lines to it. It ends with this value.
pub struct Engine {
    program: PathBuf,
    child: Child,
    to: Option<Sender<Frame>>,
    from: Receiver<Frame>,
    ring: &'static [AtomicU32],
    /// Did not fit into the ring yet.
    waiting: Option<Frame>,
    /// What the engine was told last.
    stopped: u32,
    patience: u32,
    /// Its clock is this much ahead of `since`.
    clock: Option<i64>,
    since: Instant,
    buf: Vec<u8>,
}

fn read_frame(from: &mut impl Read) -> io::Result<Frame> {
    let mut head = [0; 8];
    from.read_exact(&mut head)?;
    let [k0, k1, _, _, len @ ..] = head;
    let len = u32::from_le_bytes(len) as usize;
    if len > MESSAGE_MAX {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut b = vec![0; len];
    from.read_exact(&mut b)?;
    Ok((u16::from_le_bytes([k0, k1]), b))
}

fn read_all(from: ChildStdout, to: &Sender<Frame>) {
    let mut from = BufReader::new(from);
    // It ends with the process, when the pipe breaks.
    while let Ok(f) = read_frame(&mut from) {
        if to.send(f).is_err() {
            break;
        }
    }
}

impl Engine {
    /// Starts the engine at the link in `ring`.
    ///
    /// # Errors
    /// Why it did not start.
    pub fn start(program: &Path, ring: &'static [AtomicU32]) -> io::Result<Self> {
        let mut child = Command::new(program).arg("--serve").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::Error::other("no pipes"));
        };
        let (back, from) = channel();
        std::thread::spawn(move || read_all(stdout, &back));
        let (to, out) = channel::<Frame>();
        // A thread of its own: a full pipe must not hold up the screen.
        std::thread::spawn(move || {
            for (kind, b) in out {
                let head = [u32::from(kind).to_le_bytes(), (b.len() as u32).to_le_bytes()].concat();
                if stdin.write_all(&head).and_then(|()| stdin.write_all(&b)).and_then(|()| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            program: program.into(),
            child,
            to: Some(to),
            from,
            ring,
            waiting: None,
            stopped: 0,
            patience: 0,
            clock: None,
            since: Instant::now(),
            buf: vec![0; MESSAGE_MAX],
        })
    }

    /// Ends it, and says how to start another one.
    #[must_use]
    pub fn end(self) -> (PathBuf, &'static [AtomicU32]) {
        (self.program.clone(), self.ring)
    }

    /// Its process, for tests that let it die.
    #[must_use]
    pub fn process(&self) -> u32 {
        self.child.id()
    }

    fn tell(&self, kind: u16, b: &[u8]) {
        if let Some(to) = &self.to {
            // If it is gone, the link gets no answer, which the desk notices.
            _ = to.send((kind, b.to_vec()));
        }
    }

    /// Sleeps for `ms`, or until the engine says something. Gives how long that
    /// was, at least 1.
    pub fn rest(&mut self, ms: u64) -> u64 {
        let (start, most) = (Instant::now(), Duration::from_millis(ms));
        // While the ring is full, only this side can make room.
        if self.waiting.is_none() {
            self.waiting = self.from.recv_timeout(most).ok();
        }
        if self.waiting.is_none() {
            std::thread::sleep(most.saturating_sub(start.elapsed()));
        }
        (start.elapsed().as_millis() as u64).clamp(1, ms.max(1))
    }

    /// Brings everything both ways. `local` is the time in the owner's zone.
    /// False if the engine is gone.
    pub fn carry(&mut self, local: i64) -> bool {
        let Ok(link) = Link::join(self.ring) else { return false };
        let ahead = local - self.since.elapsed().as_secs() as i64;
        if self.clock.is_none_or(|c| (c - ahead).abs() > 1) {
            self.clock = Some(ahead);
            self.tell(CLOCK, &local.to_le_bytes());
        }
        let (stopped, patience) = (link.stopped(), link.patience());
        if core::mem::replace(&mut self.stopped, stopped) != stopped {
            self.tell(STOP, &stopped.to_le_bytes());
        }
        if core::mem::replace(&mut self.patience, patience) != patience {
            self.tell(GO_ON, &[]);
        }
        while let Ok(Some((kind, len))) = link.receive(&mut self.buf) {
            self.tell(kind, &self.buf[..len]);
        }
        loop {
            let f = match self.waiting.take() {
                Some(f) => f,
                None => match self.from.try_recv() {
                    Ok(f) => f,
                    Err(TryRecvError::Empty) => return true,
                    Err(TryRecvError::Disconnected) => return false,
                },
            };
            if link.send(f.0, &[&f.1]) == Err(LinkError::Full) {
                self.waiting = Some(f);
                return true;
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // The end of its input ends it; if it hangs, nothing is lost.
        self.to = None;
        for _ in 0..20 {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        _ = self.child.kill();
        _ = self.child.wait();
    }
}

/// Where `cargo build --profile rune` in `crates/hand-rune` puts the engine,
/// seen from this program.
#[must_use]
pub fn built() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    me.ancestors().map(|p| p.join("rune/hand-rune")).find(|p| p.is_file())
}

/// Puts an app in: a folder, a file, or only a program. `foreign`: it comes
/// from someone else.
///
/// # Errors
/// A sentence about what is wrong with it.
pub fn install(sys: &mut impl Machine, path: &Path, foreign: bool) -> Result<u32, String> {
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    let (app, icon, file);
    let bad = |e| format!("{}: {e}", path.display());
    let p = if path.is_dir() {
        app = read(&path.join(package::FILES[0]))?;
        icon = std::fs::read(path.join(package::FILES[1])).ok();
        file = read(&path.join(package::FILES[2]))?;
        package::read_folder(&app, icon.as_deref(), &file).map_err(bad)?
    } else {
        file = read(path)?;
        if file.starts_with(package::FIRST_LINE.as_bytes()) {
            package::read(&file).map_err(bad)?
        } else {
            let source = std::str::from_utf8(&file).map_err(|e| format!("{}: {e}", path.display()))?;
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("App");
            let (id, category, uses) = (package::id_of(name), "Tools".into(), Permissions(u32::MAX));
            let manifest = package::Manifest { id, name: name.into(), category, version: 1, uses };
            Package { manifest, icon: None, source }
        }
    };
    let Package { manifest: m, icon, source } = p;
    let category = EN.categories.iter().position(|c| *c == m.category.as_str()).unwrap_or(3) as u8;
    let from = foreign.then_some(("a file", "by hand-sim"));
    let app = Arrival {
        name: m.name.as_str(),
        source,
        icon,
        category,
        uses: m.uses,
        from,
        package: m.id.as_str(),
        author: None,
    };
    sys.install(&app).ok_or_else(|| format!("{}: too long, or too many programs", path.display()))
}
