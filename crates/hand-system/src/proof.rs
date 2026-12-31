//! Whether a card keeps what is written: a file of the system's own is
//! written, read again and deleted.

use crate::carry::trouble;
use hand_apps::services::Trouble;
use hand_fs::{BlockDevice, Error, File, OpenMode, Volume};

const PATH: &str = "/.handos/test";
/// More than the file system keeps in memory, so that it is the card's own
/// answer.
const LEN: u32 = 128 * 1024;
/// Of one step.
const PIECE: u32 = 8 * 1024;

pub(crate) enum Proof {
    Rest,
    Asked,
    Write(File, u32),
    Read(File, u32),
    Done(Result<u32, Trouble>),
}

/// The words of the file at byte `at`, no two sectors alike.
fn fill(at: u32, b: &mut [u8; 512]) {
    for (i, w) in b.as_chunks_mut().0.iter_mut().enumerate() {
        *w = (at + 4 * i as u32).wrapping_mul(0x9E37_79B1).to_le_bytes();
    }
}

pub(crate) async fn write_all<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    f: &mut File,
    mut rest: &[u8],
) -> Result<(), Error<D::Error>> {
    while !rest.is_empty() {
        match card.write(f, rest).await? {
            0 => return Err(Error::NoSpace),
            n => rest = rest.get(n..).unwrap_or(&[]),
        }
    }
    Ok(())
}

impl Proof {
    pub(crate) fn is_running(&self) -> bool {
        !matches!(self, Self::Rest | Self::Done(_))
    }

    /// The next piece. True at the end.
    pub(crate) async fn step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        *self = match self.go_on(card).await {
            Ok(next) => next,
            Err(e) => Self::Done(Err(trouble(&e))),
        };
        if let Self::Done(r) = self {
            // A bad card may fail here too, and the file is overwritten by
            // the next test.
            match card.remove(PATH).await {
                Err(e) if r.is_ok() => *r = Err(trouble(&e)),
                _ => {}
            }
        }
        matches!(self, Self::Done(_))
    }

    async fn go_on<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Result<Self, Error<D::Error>> {
        let (mut want, mut got) = ([0; 512], [0; 512]);
        match core::mem::replace(self, Self::Rest) {
            Self::Asked => {
                match card.create_dir("/.handos").await {
                    Ok(()) | Err(Error::AlreadyExists) => {}
                    Err(e) => return Err(e),
                }
                Ok(Self::Write(card.open(PATH, OpenMode::Truncate).await?, 0))
            }
            Self::Write(mut f, mut at) => {
                let end = at + PIECE;
                while at < end {
                    fill(at, &mut want);
                    if let Err(e) = write_all(card, &mut f, &want).await {
                        // So that what it has taken can be given back.
                        _ = card.close(f).await;
                        return Err(e);
                    }
                    at += 512;
                }
                if at < LEN {
                    return Ok(Self::Write(f, at));
                }
                card.close(f).await?;
                card.flush().await?;
                Ok(Self::Read(card.open(PATH, OpenMode::Read).await?, 0))
            }
            Self::Read(mut f, mut at) => {
                let end = at + PIECE;
                while at < end {
                    fill(at, &mut want);
                    let mut n = 0;
                    while n < got.len() {
                        match card.read(&mut f, &mut got[n..]).await? {
                            0 => return Ok(Self::Done(Err(Trouble::Damaged))),
                            m => n += m,
                        }
                    }
                    if want != got {
                        return Ok(Self::Done(Err(Trouble::Damaged)));
                    }
                    at += 512;
                }
                Ok(if at < LEN { Self::Read(f, at) } else { Self::Done(Ok(LEN / 1024)) })
            }
            other => Ok(other),
        }
    }
}
