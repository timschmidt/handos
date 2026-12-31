//! Files from here onto the card of the device.
//!
//! Once its owner has agreed the device waits ten seconds for the next piece,
//! and there is nothing else that it could hear from us. A disk that was asleep
//! can take longer. So a thread reads ahead ([`Ahead`]), and begins before the
//! device is asked anything.

use crate::trouble::Trouble;
use embedded_io_async::{Read, Write};
use hand_sync::{Error, Files, Offer, PIECE, Reason, Way};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};

/// The names of all have to fit into one message.
const MOST: usize = 32 * 1024;
/// So many pieces are read ahead: 16 MB, more than a minute on the way.
const AHEAD: usize = 4096;

/// A file that was read once already.
#[derive(Clone)]
struct Local {
    path: PathBuf,
    name: String,
    size: u64,
    sum: [u8; 32],
}

/// Reads as much as fits, or all that is left.
fn fill(f: &mut File, to: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < to.len() {
        match f.read(&mut to[n..])? {
            0 => break,
            more => n += more,
        }
    }
    Ok(n)
}

impl Local {
    fn read(path: &Path, tell: &mut impl FnMut(&str, u64, u64)) -> Result<Self, Trouble> {
        let wrong = |e| Trouble::file(path, &e);
        let no = |what: &str| Trouble::File(path.display().to_string(), what.into());
        let mut f = File::open(path).map_err(wrong)?;
        let known = f.metadata().map_err(wrong)?;
        if !known.is_file() {
            return Err(no("this is no file. Name the files of a folder one by one, as in FOLDER/*"));
        }
        let name = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| no("its name is no text"))?;
        let (mut sum, mut size, mut b) = (Sha256::new(), 0, vec![0; 1 << 16]);
        loop {
            let n = fill(&mut f, &mut b).map_err(wrong)?;
            if n == 0 {
                break;
            }
            sum.update(&b[..n]);
            size += n as u64;
            tell(name, size, known.len().max(size));
        }
        Ok(Self { path: path.into(), name: name.into(), size, sum: sum.finalize().into() })
    }
}

/// What the thread has read: a piece of the file with this number.
type Chunk = (usize, Result<Vec<u8>, Trouble>);

/// Reads the files, one after the other, a good deal before they are sent.
struct Ahead {
    pieces: Receiver<Chunk>,
    /// The file that is being sent. Those before it need not be read any more.
    at: Arc<AtomicUsize>,
}

impl Ahead {
    /// Returns when there is as much as there is room for.
    fn start(files: Vec<Local>) -> Self {
        let (give, pieces) = mpsc::sync_channel(AHEAD);
        let (full, is_full) = mpsc::channel();
        let at = Arc::new(AtomicUsize::new(0));
        let sent = at.clone();
        #[cfg(test)]
        let gate = crate::disk::cut::gate();
        std::thread::spawn(move || {
            #[cfg(test)]
            crate::disk::cut::set_gate(gate);
            let mut full = Some(full);
            for (i, f) in files.iter().enumerate() {
                let over = || sent.load(Ordering::Relaxed) > i;
                // Whoever wants the file hears of it; nobody else is there.
                if let Err(e) = f.pieces(|b| !over() && pass(&give, &mut full, (i, Ok(b)))) {
                    pass(&give, &mut full, (i, Err(e)));
                }
            }
        });
        // An error: all is read.
        _ = is_full.recv();
        Ahead { pieces, at }
    }

    /// The next piece of a file. What is left of those before it goes.
    fn next(&self, file: usize) -> Result<Vec<u8>, Trouble> {
        self.at.store(file, Ordering::Relaxed);
        loop {
            match self.pieces.recv() {
                Ok((i, piece)) if i == file => return piece,
                Ok((i, _)) if i < file => {}
                _ => return Err(Trouble::Other("The files cannot be read any more.".into())),
            }
        }
    }
}

/// Whether anybody still wants it. Says once when there is no more room.
fn pass(give: &SyncSender<Chunk>, full: &mut Option<mpsc::Sender<()>>, piece: Chunk) -> bool {
    match give.try_send(piece) {
        Ok(()) => true,
        Err(TrySendError::Full(piece)) => {
            full.take();
            give.send(piece).is_ok()
        }
        Err(TrySendError::Disconnected(_)) => false,
    }
}

impl Local {
    /// All of it, at least one piece. Ends early if `each` says so.
    fn pieces(&self, mut each: impl FnMut(Vec<u8>) -> bool) -> Result<(), Trouble> {
        let wrong = |e| Trouble::file(&self.path, &e);
        let (mut file, mut left) = (File::open(&self.path).map_err(wrong)?, self.size);
        loop {
            #[cfg(test)]
            crate::disk::cut::works().map_err(wrong)?;
            let mut b = vec![0; left.min(PIECE as u64) as usize];
            if fill(&mut file, &mut b).map_err(wrong)? < b.len() {
                return Err(Trouble::File(self.path.display().to_string(), "it has become shorter just now".into()));
            }
            left -= b.len() as u64;
            if !each(b) || left == 0 {
                return Ok(());
            }
        }
    }
}

/// Files that can go.
pub struct Ready {
    files: Vec<Local>,
    ahead: Ahead,
}

impl Ready {
    #[must_use]
    pub fn count(&self) -> usize {
        self.files.len()
    }
}

/// Looks at all of them before the device is asked anything. `tell` gets a
/// name, and how much of it was read.
pub fn read(paths: &[&Path], mut tell: impl FnMut(&str, u64, u64)) -> Result<Ready, Trouble> {
    let all = paths.iter().map(|p| Local::read(p, &mut tell)).collect::<Result<Vec<_>, _>>()?;
    for (i, f) in all.iter().enumerate() {
        // The card does not tell capital letters from small ones.
        if all[..i].iter().any(|g| g.name.to_lowercase() == f.name.to_lowercase()) {
            return Err(Trouble::Other(format!("Two of the files are called {}.", f.name)));
        }
    }
    Ok(Ready { ahead: Ahead::start(all.clone()), files: all })
}

/// Sends them into `folder` of the card, with `replace` also in the place of
/// others. `tell` gets each file with the bytes
/// that are there, and at its end why it is not there, if so. Returns how
/// many are on the card.
pub async fn put<S: Read + Write>(
    mut device: Files<'_, S>,
    ready: &Ready,
    folder: &str,
    replace: bool,
    mut tell: impl FnMut(&str, u64, u64, Option<Result<(), Reason>>),
) -> Result<usize, Trouble> {
    let files = &ready.files;
    let bytes = files.iter().map(|f| f.size).sum();
    let names = files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join("\0");
    if replace && names.len() + folder.len() > MOST {
        return Err(Trouble::Other("These are too many files for one time with --replace.".into()));
    }
    let replace = replace.then_some(names.as_str());
    device.offer(&Offer { count: files.len() as u32, bytes, folder, replace }).await?;
    let mut kept = 0;
    for (i, f) in files.iter().enumerate() {
        let end = send(&mut device, f, || ready.ahead.next(i), |done| tell(&f.name, done, f.size, None)).await?;
        kept += usize::from(end.is_ok());
        tell(&f.name, f.size, f.size, Some(end));
    }
    device.finish().await?;
    Ok(kept)
}

async fn send<S: Read + Write>(
    device: &mut Files<'_, S>,
    f: &Local,
    mut next: impl FnMut() -> Result<Vec<u8>, Trouble>,
    mut tell: impl FnMut(u64),
) -> Result<Result<(), Reason>, Trouble> {
    let mut place = match device.file(&f.name, f.size, &f.sum).await? {
        // This tool does not go on with a file so far.
        Way::At(0) => 0,
        Way::Left(why) => return Ok(Err(why)),
        Way::At(_) | Way::Kept => return Err(Error::Broken.into()),
    };
    let mut ahead = 0;
    loop {
        if ahead < Files::<S>::AHEAD && (place < f.size || f.size == 0 && ahead == 0) {
            let b = next()?;
            device.piece(&b).await?;
            (place, ahead) = (place + b.len() as u64, ahead + 1);
            continue;
        }
        match device.way().await? {
            Way::At(done) => tell(done),
            Way::Kept => return Ok(Ok(())),
            Way::Left(why) => return Ok(Err(why)),
        }
        // More answers than pieces, or the last one without an end.
        ahead = ahead.checked_sub(1).filter(|a| *a > 0 || place < f.size).ok_or(Error::Broken)?;
    }
}
