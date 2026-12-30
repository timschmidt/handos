//! Files from here onto the card of the device.

use crate::trouble::Trouble;
use embedded_io_async::{Read, Write};
use hand_sync::{Error, Files, Offer, PIECE, Reason, Way};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// The names of all have to fit into one message.
const MOST: usize = 32 * 1024;

/// A file that was read once already.
pub struct Local {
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
    fn read(path: &Path) -> Result<Self, Trouble> {
        let wrong = |e| Trouble::file(path, &e);
        let no = |what: &str| Trouble::File(path.display().to_string(), what.into());
        let mut f = File::open(path).map_err(wrong)?;
        if !f.metadata().map_err(wrong)?.is_file() {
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
        }
        Ok(Self { path: path.into(), name: name.into(), size, sum: sum.finalize().into() })
    }
}

/// Looks at all of them before the device is asked anything.
pub fn read(paths: &[&Path]) -> Result<Vec<Local>, Trouble> {
    let all = paths.iter().map(|p| Local::read(p)).collect::<Result<Vec<_>, _>>()?;
    for (i, f) in all.iter().enumerate() {
        // The card does not tell capital letters from small ones.
        if all[..i].iter().any(|g| g.name.to_lowercase() == f.name.to_lowercase()) {
            return Err(Trouble::Other(format!("Two of the files are called {}.", f.name)));
        }
    }
    Ok(all)
}

/// Sends them into `folder` of the card, with `replace` also in the place of
/// others. `tell` gets each file with the bytes
/// that are there, and at its end why it is not there, if so. Returns how
/// many are on the card.
pub async fn put<S: Read + Write>(
    mut device: Files<'_, S>,
    files: &[Local],
    folder: &str,
    replace: bool,
    mut tell: impl FnMut(&str, u64, u64, Option<Result<(), Reason>>),
) -> Result<usize, Trouble> {
    let bytes = files.iter().map(|f| f.size).sum();
    let names = files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join("\0");
    if replace && names.len() + folder.len() > MOST {
        return Err(Trouble::Other("These are too many files for one time with --replace.".into()));
    }
    let replace = replace.then_some(names.as_str());
    device.offer(&Offer { count: files.len() as u32, bytes, folder, replace }).await?;
    let mut kept = 0;
    for f in files {
        let end = send(&mut device, f, |done| tell(&f.name, done, f.size, None)).await?;
        kept += usize::from(end.is_ok());
        tell(&f.name, f.size, f.size, Some(end));
    }
    device.finish().await?;
    Ok(kept)
}

async fn send<S: Read + Write>(
    device: &mut Files<'_, S>,
    f: &Local,
    mut tell: impl FnMut(u64),
) -> Result<Result<(), Reason>, Trouble> {
    let wrong = |e| Trouble::file(&f.path, &e);
    let mut file = File::open(&f.path).map_err(wrong)?;
    let mut place = match device.file(&f.name, f.size, &f.sum).await? {
        // This tool does not go on with a file so far.
        Way::At(0) => 0,
        Way::Left(why) => return Ok(Err(why)),
        Way::At(_) | Way::Kept => return Err(Error::Broken.into()),
    };
    let (mut ahead, mut b) = (0, [0; PIECE]);
    loop {
        if ahead < Files::<S>::AHEAD && (place < f.size || f.size == 0 && ahead == 0) {
            let want = (f.size - place).min(PIECE as u64) as usize;
            if fill(&mut file, &mut b[..want]).map_err(wrong)? < want {
                return Err(Trouble::File(f.path.display().to_string(), "it has become shorter just now".into()));
            }
            device.piece(&b[..want]).await?;
            (place, ahead) = (place + want as u64, ahead + 1);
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
