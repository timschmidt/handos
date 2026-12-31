//! Files of the card for a paired computer. Only reads: [`crate::incoming`]
//! has the task that does it, piece by piece, and lends the card for each.

use crate::folder::{Path, below};
use crate::put::Failed;
use crate::real::{drawer, is_shown, real};
use hand_apps::services::Drawer;
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, File, Locator, Volume};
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

type Card<'a, 'v, D> = &'a mut Volume<'v, D>;

impl Source {
    pub async fn find<D: BlockDevice>(card: Card<'_, '_, D>, folder: &str, e: &mut DirEntry) -> Result<Self, Failed> {
        let mut to = Path::new();
        let there = real(card, folder.trim_end_matches('/'), e, &mut to).await? && (to.is_empty() || e.is_dir());
        Ok(Self { folder: to, drawer: drawer(&to), there, list: None, file: None })
    }

    /// Its file with this name, if the owner would see it in Files. Its entry is in `e` then.
    async fn look_up<D: BlockDevice>(
        &self,
        card: Card<'_, '_, D>,
        name: &str,
        e: &mut DirEntry,
    ) -> Result<Path, Failed> {
        let path = below(&self.folder, name).ok_or(Failed::Path)?;
        if !self.there || name.is_empty() || name.contains('/') {
            return Err(Failed::Missing);
        }
        match card.stat(&path, e).await {
            Ok(()) if !e.is_dir() && is_shown(e) => below(&self.folder, e.name()).ok_or(Failed::Path),
            Ok(()) | Err(Error::NotFound | Error::NotADirectory | Error::InvalidName) => Err(Failed::Missing),
            Err(e) => Err(e.into()),
        }
    }

    /// 0 also if there is none. With `opens` it is to be read, and has to be
    /// there.
    pub async fn size<D: BlockDevice>(
        &mut self,
        card: Card<'_, '_, D>,
        name: &str,
        opens: bool,
        e: &mut DirEntry,
    ) -> Result<u64, Failed> {
        self.file = None;
        let at = match self.look_up(card, name, e).await {
            Err(Failed::Missing | Failed::Path) if !opens => return Ok(0),
            at => at?,
        };
        if opens {
            self.file = Some(Open { file: card.open_entry(e)?, at, entry: e.locator() });
        }
        Ok(e.size())
    }

    /// The next piece; 0 bytes at the end. None: ask again.
    pub async fn read<D: BlockDevice>(
        &mut self,
        card: Card<'_, '_, D>,
        to: &mut [u8],
    ) -> Result<Option<usize>, Failed> {
        let Open { file, at, entry } = self.file.as_mut().ok_or(Failed::Missing)?;
        let name = at.rsplit_once('/').map_or("", |p| p.1);
        // The owner may have deleted it a moment ago. Its place on the card
        // may then belong to something that nobody has agreed to.
        let now = match card.open_at(*entry, name).await {
            Err(Error::NotFound | Error::IsADirectory) => return Err(Failed::Changed),
            now => now?,
        };
        if (now.size(), now.first_cluster()) != (file.size(), file.first_cluster()) {
            return Err(Failed::Changed);
        }
        match card.read_step(file, to).await {
            Err(Error::Again) => Ok(None),
            n => Ok(Some(n?)),
        }
    }

    /// As much of the list as there is room for: bytes, 0 at its end. None if
    /// there were only hidden ones so far: ask again.
    pub async fn list<D: BlockDevice>(
        &mut self,
        card: Card<'_, '_, D>,
        to: &mut [u8],
        e: &mut DirEntry,
    ) -> Result<Option<usize>, Failed> {
        if !self.there {
            return Err(Failed::Missing);
        }
        let path = if self.folder.is_empty() { "/" } else { self.folder.as_str() };
        let at = match &mut self.list {
            Some(at) => at,
            None => self.list.insert(card.open_dir(path).await?),
        };
        let mut len = 0;
        for _ in 0..AT_ONCE {
            if len + ITEM > to.len() {
                break;
            }
            match card.read_dir_step(at, e).await {
                Err(Error::Again) => break,
                Ok(true) => {}
                Ok(false) => return Ok(Some(len)),
                Err(e) => return Err(e.into()),
            }
            if is_shown(e) {
                let size = if e.is_dir() { 0 } else { e.size() };
                let item = Item { folder: e.is_dir(), size, name: e.name() };
                len = item.write(to, len).unwrap_or(len);
            }
        }
        Ok((len > 0).then_some(len))
    }
}
