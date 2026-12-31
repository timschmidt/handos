//! Files from the card of the device, into a folder here.
//!
//! The device waits a minute for the next request, and ten seconds for somebody
//! to take what it sends; and there is nothing else that it could hear from us.
//! A large file can take longer to its disk. So a thread writes ([`Writer`])
//! while the session goes on, and has the time that it needs after it.

use crate::disk;
use crate::trouble::Trouble;
use crate::work::{Progress, Tell};
use embedded_io_async::{Read, Write};
use hand_sync::{Error, Fetch, Names, Next, Reason, is_hidden};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;

/// A file on its way; hidden, and gone when it did not come whole.
const NEW: &str = ".handsync-get.tmp";
/// The names of one question have to fit into one message.
const MOST: usize = 32 * 1024;
/// So many pieces wait for a slow disk: 64 MB, some minutes on the way. Then
/// the device has to wait too.
const WAITING: usize = 16 * 1024;
/// Flushed after so many bytes: the end of a large file does not take all the
/// time at once then, and a disk that is too slow slows down the line in time.
const FLUSH: usize = 8 << 20;

/// A file of the card.
#[derive(Debug, PartialEq, Eq)]
pub struct Wanted {
    /// Without a slash at its end: empty for the root of the card.
    folder: String,
    name: String,
    to: PathBuf,
}

/// As the card has it: with a slash in front, and none at the end.
fn on_card(path: &str) -> String {
    let path = path.trim_end_matches('/');
    if path.is_empty() || path.starts_with('/') { path.into() } else { format!("/{path}") }
}

/// The owner is asked for these by themselves, whatever else is wanted. The
/// device sees to that; here it is only for the order: they come last.
fn is_private(folder: &str) -> bool {
    let first = folder.split('/').nth(1).unwrap_or("").to_lowercase();
    first == "recordings" || first == "tracks"
}

/// Looks at all of them before the device is asked anything. Those of one
/// folder are together.
pub fn plan(paths: &[&str], dir: &Path, replace: bool) -> Result<Vec<Wanted>, Trouble> {
    let wrong = |file: &Path, what: &str| Trouble::File(file.display().to_string(), what.into());
    if !dir.is_dir() {
        return Err(wrong(dir, "no such folder here"));
    }
    let mut all: Vec<Wanted> = Vec::new();
    for path in paths {
        let whole = on_card(path);
        let (folder, name) = whole.rsplit_once('/').unwrap_or_default();
        if path.ends_with('/') || matches!(name, "" | "." | "..") || name.contains('\0') {
            return Err(wrong(Path::new(path), "name a file, as in /Music/Song.mp3. handsync get --list shows them"));
        }
        let to = dir.join(name);
        if all.iter().any(|w| w.to == to) {
            return Err(Trouble::Other(format!("Two of the files are called {name}.")));
        }
        match disk::look(&to).map_err(|e| Trouble::file(&to, &e))? {
            Some(m) if !m.is_file() => return Err(wrong(&to, "this is there already, and it is no file")),
            Some(_) if !replace => return Err(wrong(&to, "this is there already. --replace writes over it")),
            _ => {}
        }
        all.push(Wanted { folder: folder.into(), name: name.into(), to });
    }
    all.sort_by(|a, b| (is_private(&a.folder), &a.folder).cmp(&(is_private(&b.folder), &b.folder)));
    for w in all.chunk_by(|a, b| a.folder == b.folder) {
        if w.iter().map(|w| w.name.len() + 1).sum::<usize>() + w[0].folder.len() > MOST {
            return Err(Trouble::Other("These are too many files for one time.".into()));
        }
    }
    Ok(all)
}

/// Goes when it was not moved to its place.
struct New(PathBuf);

impl Drop for New {
    fn drop(&mut self) {
        _ = fs::remove_file(&self.0);
    }
}

impl New {
    fn begin(dir: &Path) -> io::Result<(Self, File)> {
        let new = New(dir.join(NEW));
        match fs::remove_file(&new.0) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        // It may be a recording.
        let f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new.0)?;
        Ok((new, f))
    }

    /// Something can have come there meanwhile.
    fn finish(self, to: &Path, replace: bool) -> io::Result<()> {
        if replace {
            return fs::rename(&self.0, to);
        }
        match fs::hard_link(&self.0, to) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
            // Not every file system has links.
            Err(_) if disk::look(to)?.is_none() => fs::rename(&self.0, to),
            Err(_) => Err(io::ErrorKind::AlreadyExists.into()),
        }
    }
}

/// What the thread is to do.
enum Order {
    /// The file with this number begins. Another one that was not kept goes.
    Begin(usize),
    Piece(Vec<u8>),
    /// All of it came.
    Keep,
}

/// Ends when nobody gives orders any more, or after the first trouble.
fn write(all: &[PathBuf], replace: bool, orders: &Receiver<Order>, said: &mpsc::Sender<Said>) {
    let mut open: Option<(usize, New, File, usize)> = None;
    let mut last = 0;
    for order in orders {
        let done = match (order, &mut open) {
            (Order::Begin(i), _) => {
                (open, last) = (None, i);
                let dir = all[i].parent().unwrap_or(Path::new("."));
                New::begin(dir).map(|(new, file)| open = Some((i, new, file, 0)))
            }
            (Order::Piece(b), Some((_, new, file, loose))) => {
                *loose += b.len();
                let written = file.write_all(&b);
                if written.is_ok() && *loose >= FLUSH {
                    *loose = 0;
                    disk::flush(file, &new.0)
                } else {
                    written
                }
            }
            (Order::Keep, _) => match open.take() {
                Some((i, new, file, _)) => {
                    let to = &all[i];
                    let done = disk::flush(&file, &new.0)
                        .and_then(|()| new.finish(to, replace))
                        .and_then(|()| disk::sync_dir(to.parent().unwrap_or(Path::new("."))));
                    if done.is_ok() {
                        _ = said.send((i, Ok(())));
                    }
                    done
                }
                None => Ok(()),
            },
            (Order::Piece(_), None) => Ok(()),
        };
        if done.is_err() {
            _ = said.send((last, done));
            return;
        }
    }
}

/// What has become of the file with this number.
type Said = (usize, io::Result<()>);

/// Its orders are carried out by a thread, in time.
struct Writer<'a, T> {
    files: &'a [Wanted],
    /// Of those that have come.
    sizes: Vec<u64>,
    /// It ends when this goes.
    orders: Option<SyncSender<Order>>,
    said: Receiver<Said>,
    thread: JoinHandle<()>,
    kept: usize,
    wrong: Option<Trouble>,
    tell: T,
}

impl<'a, T: FnMut(&str, u64, u64, Option<Result<(), Reason>>)> Writer<'a, T> {
    fn start(files: &'a [Wanted], replace: bool, tell: T) -> Self {
        let (orders, todo) = mpsc::sync_channel(WAITING);
        let (say, said) = mpsc::channel();
        let all: Vec<PathBuf> = files.iter().map(|w| w.to.clone()).collect();
        #[cfg(test)]
        let gate = disk::cut::gate();
        let thread = std::thread::spawn(move || {
            #[cfg(test)]
            disk::cut::set_gate(gate);
            write(&all, replace, &todo, &say);
        });
        Writer { files, sizes: vec![0; files.len()], orders: Some(orders), said, thread, kept: 0, wrong: None, tell }
    }

    fn hear(&mut self, (i, end): Said) {
        let w = &self.files[i];
        match end {
            Ok(()) => {
                self.kept += 1;
                (self.tell)(&w.name, self.sizes[i], self.sizes[i], Some(Ok(())));
            }
            Err(e) => self.wrong = Some(Trouble::file(&w.to, &e)),
        }
    }

    /// False if it has stopped.
    fn give(&mut self, order: Order) -> bool {
        let taken = self.orders.as_ref().is_some_and(|o| o.send(order).is_ok());
        while let Ok(said) = self.said.try_recv() {
            self.hear(said);
        }
        taken && self.wrong.is_none()
    }

    /// Waits until all is on the disk that came whole. Returns how many files
    /// those are.
    fn end(mut self, tell: Option<Tell>, whole: usize) -> Result<usize, Trouble> {
        self.orders = None;
        let left = whole.saturating_sub(self.kept);
        let mut progress = Progress::new(tell.filter(|_| left > 0), "Waiting for the disk", left);
        while let Ok(said) = self.said.recv() {
            progress.step();
            self.hear(said);
        }
        drop(progress);
        if self.thread.join().is_err() {
            return Err(Trouble::Other("The files could not be written.".into()));
        }
        self.wrong.map_or(Ok(self.kept), Err)
    }
}

/// Fetches them. `tell` is as for [`crate::put::put`], and `waits` for the
/// disk at the end. Returns how many came. Those that came whole stay, also
/// if there is trouble with a later one.
pub async fn get<S: Read + Write>(
    device: Fetch<'_, S>,
    files: &[Wanted],
    replace: bool,
    tell: impl FnMut(&str, u64, u64, Option<Result<(), Reason>>),
    waits: Option<Tell>,
) -> Result<usize, Trouble> {
    let mut writer = Writer::start(files, replace, tell);
    let mut whole = 0;
    // The device is let go here, whatever has happened.
    let end = fetch(device, files, &mut writer, &mut whole).await;
    let kept = writer.end(waits, whole)?;
    end.map(|()| kept)
}

/// Ends early without an error if the writer has stopped, which knows why.
async fn fetch<S: Read + Write, T: FnMut(&str, u64, u64, Option<Result<(), Reason>>)>(
    mut device: Fetch<'_, S>,
    files: &[Wanted],
    writer: &mut Writer<'_, T>,
    whole: &mut usize,
) -> Result<(), Trouble> {
    let mut number = 0;
    for folder in files.chunk_by(|a, b| a.folder == b.folder) {
        let names: Vec<_> = folder.iter().map(|w| w.name.as_str()).collect();
        device.want(&Names { folder: &folder[0].folder, names: &names.join("\0") }).await?;
        for w in folder {
            match one(&mut device, w, number, writer).await? {
                One::Whole => *whole += 1,
                One::Left(why) => (writer.tell)(&w.name, 0, 0, Some(Err(why))),
                One::Stopped => return Ok(()),
            }
            number += 1;
        }
    }
    Ok(device.finish().await?)
}

enum One {
    /// The writer will say when it is in its place.
    Whole,
    Left(Reason),
    Stopped,
}

async fn one<S: Read + Write, T: FnMut(&str, u64, u64, Option<Result<(), Reason>>)>(
    device: &mut Fetch<'_, S>,
    w: &Wanted,
    number: usize,
    writer: &mut Writer<'_, T>,
) -> Result<One, Trouble> {
    let size = match device.file(&w.name).await? {
        Ok(size) => size,
        Err(why) => return Ok(One::Left(why)),
    };
    writer.sizes[number] = size;
    if !writer.give(Order::Begin(number)) {
        return Ok(One::Stopped);
    }
    let (mut done, mut sum) = (0, Sha256::new());
    (writer.tell)(&w.name, done, size, None);
    loop {
        let piece = match device.next().await? {
            Next::Piece(b) => b.to_vec(),
            Next::Left(why) => return Ok(One::Left(why)),
            Next::End(s) if done != size || sum.finalize_reset()[..] != s => return Ok(One::Left(Reason::Damaged)),
            Next::End(_) => break,
        };
        done += piece.len() as u64;
        if done > size {
            return Err(Error::Broken.into());
        }
        sum.update(&piece);
        if !writer.give(Order::Piece(piece)) {
            return Ok(One::Stopped);
        }
        (writer.tell)(&w.name, done, size, None);
    }
    Ok(if writer.give(Order::Keep) { One::Whole } else { One::Stopped })
}

/// A line of the list: a folder or a file, its size, and its name.
pub struct Row {
    pub folder: bool,
    pub size: u64,
    pub name: String,
}

/// What is in a folder of the card: folders first, then by name.
pub async fn list<S: Read + Write>(mut device: Fetch<'_, S>, folder: &str) -> Result<Vec<Row>, Trouble> {
    let mut all = Vec::new();
    let mut add = |i: hand_sync::Item<'_>| {
        // A name must not do anything to the terminal, nor look like another.
        let name = i.name.chars().map(|c| if c.is_control() || is_hidden(c) { '?' } else { c }).collect();
        all.push(Row { folder: i.folder, size: i.size, name });
    };
    device.list(&on_card(folder), &mut add).await?;
    device.finish().await?;
    all.sort_by_key(|r| (!r.folder, r.name.to_lowercase()));
    Ok(all)
}
