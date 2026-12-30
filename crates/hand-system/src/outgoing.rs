//! Files of the card for a paired computer. Only reads: [`crate::incoming`]
//! has the task that does it, piece by piece.

use crate::folder::{Path, below};
use crate::put::{Cards, Failed};
use crate::real::{drawer, is_shown, real};
use hand_apps::services::Drawer;
use hand_fs::{DirCursor, DirEntry, Error, File, Locator};
use hand_sync::{ITEM, Item};

/// Entries that one step reads.
const AT_ONCE: usize = 24;

/// A folder that a computer has asked for.
pub(crate) struct Source {
    pub folder: Path,
    pub drawer: Drawer,
    /// It was there when the owner was asked. If not, nothing is: what comes
    /// into its place later was not asked for.
    there: bool,
    list: Option<DirCursor>,
    file: Option<Open>,
}

struct Open {
    file: File,
    at: Path,
    /// Its entry, which must stay what it is.
    entry: Locator,
}

impl Source {
    pub async fn find(card: &mut impl Cards, folder: &str, e: &mut DirEntry) -> Result<Self, Failed> {
        let mut to = Path::new();
        let there = card
            .with(async |card| {
                let there = real(card, folder.trim_end_matches('/'), e, &mut to).await?;
                Ok(there && (to.is_empty() || e.is_dir()))
            })
            .await?;
        Ok(Self { folder: to, drawer: drawer(&to), there, list: None, file: None })
    }

    /// Its file with this name, if the owner would see it in Files. Its entry is in `e` then.
    async fn look_up(&self, card: &mut impl Cards, name: &str, e: &mut DirEntry) -> Result<Path, Failed> {
        let path = below(&self.folder, name).ok_or(Failed::Path)?;
        if !self.there || name.is_empty() || name.contains('/') {
            return Err(Failed::Missing);
        }
        card.with(async |card| match card.stat(&path, e).await {
            Ok(()) if !e.is_dir() && is_shown(e) => below(&self.folder, e.name()).ok_or(Failed::Path),
            Ok(()) | Err(Error::NotFound | Error::NotADirectory | Error::InvalidName) => Err(Failed::Missing),
            Err(e) => Err(e.into()),
        })
        .await
    }

    /// 0 also if there is none.
    pub async fn size(&self, card: &mut impl Cards, name: &str, e: &mut DirEntry) -> Result<u64, Failed> {
        match self.look_up(card, name, e).await {
            Ok(_) => Ok(e.size()),
            Err(Failed::Missing | Failed::Path) => Ok(0),
            Err(why) => Err(why),
        }
    }

    pub async fn open(&mut self, card: &mut impl Cards, name: &str, e: &mut DirEntry) -> Result<u64, Failed> {
        self.file = None;
        let at = self.look_up(card, name, e).await?;
        let file = card.with(async |card| Ok(card.open_entry(e)?)).await?;
        self.file = Some(Open { file, at, entry: e.locator() });
        Ok(e.size())
    }

    /// The next piece; 0 bytes at the end.
    pub async fn read(&mut self, card: &mut impl Cards, to: &mut [u8]) -> Result<usize, Failed> {
        let Open { file, at, entry } = self.file.as_mut().ok_or(Failed::Missing)?;
        let name = at.rsplit_once('/').map_or("", |p| p.1);
        card.with(async |card| {
            // The owner may have deleted it a moment ago. Its place on the card
            // may then belong to something that nobody has agreed to.
            let now = match card.open_at(*entry, name).await {
                Err(Error::NotFound | Error::IsADirectory) => return Err(Failed::Changed),
                now => now?,
            };
            if (now.size(), now.first_cluster()) != (file.size(), file.first_cluster()) {
                return Err(Failed::Changed);
            }
            Ok(card.read_exact_or_eof(file, to).await?)
        })
        .await
    }

    /// As much of the list as there is room for: bytes, 0 at its end.
    pub async fn list(&mut self, card: &mut impl Cards, to: &mut [u8], e: &mut DirEntry) -> Result<usize, Failed> {
        if !self.there {
            return Err(Failed::Missing);
        }
        let path = if self.folder.is_empty() { "/" } else { self.folder.as_str() };
        let list = &mut self.list;
        let (mut len, mut over) = (0, false);
        // Hidden ones alone are no end.
        while len == 0 && !over {
            card.with(async |card| {
                let at = match list {
                    Some(at) => at,
                    None => list.insert(card.open_dir(path).await?),
                };
                for _ in 0..AT_ONCE {
                    if len + ITEM > to.len() {
                        break;
                    }
                    if !card.read_dir(at, e).await? {
                        over = true;
                        break;
                    }
                    if is_shown(e) {
                        let size = if e.is_dir() { 0 } else { e.size() };
                        let item = Item { folder: e.is_dir(), size, name: e.name() };
                        len = item.write(to, len).unwrap_or(len);
                    }
                }
                Ok(())
            })
            .await?;
        }
        Ok(len)
    }
}
