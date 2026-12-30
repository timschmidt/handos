//! Files from the card of the device, into a folder here.

use crate::disk;
use crate::trouble::Trouble;
use embedded_io_async::{Read, Write};
use hand_sync::{Error, Fetch, Names, Next, Reason, is_hidden};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// A file on its way; hidden, and gone when it did not come whole.
const NEW: &str = ".handsync-get.tmp";
/// The names of one question have to fit into one message.
const MOST: usize = 32 * 1024;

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

/// Fetches them. `tell` is as for [`crate::put::put`]. Returns how many came.
pub async fn get<S: Read + Write>(
    mut device: Fetch<'_, S>,
    files: &[Wanted],
    replace: bool,
    mut tell: impl FnMut(&str, u64, u64, Option<Result<(), Reason>>),
) -> Result<usize, Trouble> {
    let mut came = 0;
    for folder in files.chunk_by(|a, b| a.folder == b.folder) {
        let names: Vec<_> = folder.iter().map(|w| w.name.as_str()).collect();
        device.want(&Names { folder: &folder[0].folder, names: &names.join("\0") }).await?;
        for w in folder {
            let mut size = 0;
            let end = one(&mut device, w, replace, |done, all| {
                size = all;
                tell(&w.name, done, all, None);
            })
            .await?;
            came += usize::from(end.is_ok());
            tell(&w.name, size, size, Some(end));
        }
    }
    device.finish().await?;
    Ok(came)
}

async fn one<S: Read + Write>(
    device: &mut Fetch<'_, S>,
    w: &Wanted,
    replace: bool,
    mut tell: impl FnMut(u64, u64),
) -> Result<Result<(), Reason>, Trouble> {
    let wrong = |e| Trouble::file(&w.to, &e);
    let size = match device.file(&w.name).await? {
        Ok(size) => size,
        Err(why) => return Ok(Err(why)),
    };
    let (new, mut file) = New::begin(w.to.parent().unwrap_or(Path::new("."))).map_err(wrong)?;
    let (mut done, mut sum) = (0, Sha256::new());
    tell(done, size);
    loop {
        match device.next().await? {
            Next::Piece(b) => {
                done += b.len() as u64;
                if done > size {
                    return Err(Error::Broken.into());
                }
                sum.update(b);
                file.write_all(b).map_err(wrong)?;
                tell(done, size);
            }
            Next::Left(why) => return Ok(Err(why)),
            Next::End(s) if done != size || sum.finalize_reset()[..] != s => return Ok(Err(Reason::Damaged)),
            Next::End(_) => break,
        }
    }
    file.sync_all().map_err(wrong)?;
    new.finish(&w.to, replace).map_err(wrong)?;
    Ok(Ok(()))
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
