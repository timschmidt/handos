//! Looks for `.conf` files on the card, for the list in the settings: in no
//! folder, and in each that lies in none. A short piece at a time, as somebody
//! may be hearing music from the same card.

use crate::Work;
use crate::folder::{HIDDEN, Path, below, short};
use hand_apps::services::{VpnFound, VpnSearch};
use hand_fs::{BlockDevice, DirCursor, DirEntry, Volume};
use hand_ui::Str;

/// So many fit on the page without moving it.
const MOST: usize = 6;
/// Entries that one step reads.
const AT_ONCE: usize = 24;
const END: &str = ".conf";

/// See the [module's](self) description.
#[derive(Default)]
pub(crate) struct Search {
    pub(crate) state: VpnSearch,
    /// The owner has opened the list. Another card is searched too then.
    asked: bool,
    /// And the place of each in its folder.
    rows: [(VpnFound, u32); MOST],
    len: usize,
    top: Option<DirCursor>,
    /// The folder that is looked into.
    inner: Option<(Str<64>, DirCursor)>,
    /// Every other step is somebody else's.
    waits: bool,
}

/// How the card names the folder that the list names.
pub(super) fn path(folder: &str) -> Option<Path> {
    if folder.is_empty() { Some(Path::new()) } else { below("", folder) }
}

impl Search {
    pub(super) fn new(has_card: bool) -> Self {
        let state = if has_card { VpnSearch::Looking } else { VpnSearch::NoCard };
        Self { state, asked: true, ..Self::default() }
    }

    /// There is another card, or none.
    pub(super) fn set_card(&mut self, there: bool) {
        if self.asked {
            *self = Self::new(there);
        }
    }

    pub(super) fn get(&self, i: usize) -> Option<(VpnFound, u32)> {
        self.rows[..self.len].get(i).copied()
    }

    pub(crate) fn is_looking(&self) -> bool {
        self.state == VpnSearch::Looking
    }

    pub(crate) async fn step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, e: &mut DirEntry) -> Work {
        self.waits = self.is_looking() && !self.waits;
        if !self.waits {
            return Work::Idle;
        }
        let before = self.len;
        for _ in 0..AT_ONCE {
            if self.top.is_none() {
                self.top = card.open_dir("/").await.ok();
            }
            let at = match (&mut self.inner, &mut self.top) {
                (Some((_, at)), _) | (None, Some(at)) => at,
                (None, None) => return self.end(VpnSearch::Done),
            };
            // A folder that is damaged from here on has shown what it has.
            if !card.read_dir(at, e).await.unwrap_or(false) {
                if self.inner.take().is_none() {
                    return self.end(VpnSearch::Done);
                }
                continue;
            }
            let name = e.name();
            if name.starts_with('.') || e.attributes() & HIDDEN != 0 {
                continue;
            }
            if e.is_dir() {
                let folder = Str::<64>::from(name);
                if self.inner.is_none()
                    && folder.len() == name.len()
                    && let Some(path) = path(name)
                    && let Ok(at) = card.open_dir(&path).await
                {
                    self.inner = Some((folder, at));
                }
                continue;
            }
            let end = name.len().checked_sub(END.len()).and_then(|n| name.get(n..));
            if !end.is_some_and(|x| x.eq_ignore_ascii_case(END)) {
                continue;
            }
            let Some(row) = self.rows.get_mut(self.len) else { return self.end(VpnSearch::Full) };
            let folder = self.inner.map_or(Str::new(), |i| i.0);
            *row = (VpnFound { name: short(name), folder }, e.index());
            self.len += 1;
        }
        if self.len == before { Work::More } else { Work::Changed }
    }

    fn end(&mut self, state: VpnSearch) -> Work {
        self.state = state;
        Work::Changed
    }
}
