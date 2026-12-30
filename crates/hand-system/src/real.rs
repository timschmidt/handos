//! Where a path on the card really leads.
//!
//! A FAT card has a second, short name for each long one: `HANDOS~1` is our
//! own folder, and `RECORD~1` that of the recordings. So nobody can tell from
//! a path that somebody else has typed what is behind it. What comes from a
//! computer is looked up part by part, and then goes by the names that the
//! card has.

use crate::folder::{HIDDEN, Path, below};
use crate::put::Failed;
use crate::walks;
use hand_apps::services::Drawer;
use hand_fs::unicode::eq_ignore_case;
use hand_fs::{BlockDevice, DirEntry, Error, Volume};

/// Whether this is a name that the owner sees in Files.
pub(crate) fn is_shown(e: &DirEntry) -> bool {
    !e.name().starts_with('.') && e.attributes() & HIDDEN == 0
}

/// Writes down how the card calls `path`, which is empty for the root, and
/// leaves its entry in `e`. False if it is not there: then `to` ends as `path`
/// does.
///
/// # Errors
/// [`Failed::Path`] if it leads to where the owner does not see it.
pub(crate) async fn real<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    path: &str,
    e: &mut DirEntry,
    to: &mut Path,
) -> Result<bool, Failed> {
    to.clear();
    if path.is_empty() {
        return Ok(true);
    }
    let mut there = true;
    for part in path.strip_prefix('/').ok_or(Failed::Path)?.split('/') {
        if part.is_empty() || part.starts_with('.') {
            return Err(Failed::Path);
        }
        let mut next = below(to, part).ok_or(Failed::Path)?;
        if there {
            match card.stat(&next, e).await {
                Ok(()) if is_shown(e) => next = below(to, e.name()).ok_or(Failed::Path)?,
                Ok(()) => return Err(Failed::Path),
                Err(Error::NotFound | Error::NotADirectory) => there = false,
                Err(e) => return Err(e.into()),
            }
        }
        *to = next;
    }
    Ok(there)
}

/// What the owner keeps there. For a path out of [`real`].
pub(crate) fn drawer(path: &str) -> Drawer {
    let first = path.split('/').nth(1).unwrap_or("");
    let is = |folder: &str| eq_ignore_case(first, folder.trim_start_matches('/'));
    match () {
        () if is(hand_recorder::name::FOLDER) => Drawer::Recordings,
        () if is(walks::FOLDER) => Drawer::Tracks,
        () => Drawer::Other,
    }
}
