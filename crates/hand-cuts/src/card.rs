//! A memory card. One step is a block of 512 bytes, also within a write of many.
use crate::{Dice, Medium, Tear};
use hand_fs::host::{HostError, SparseDisk, block_on};
use hand_fs::{BlockDevice, CacheSlot, DirEntry, Error, MountOptions, OpenMode, Sector, Volume};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

struct Inner {
    disk: SparseDisk,
    /// It was written to since the last copy.
    dirty: bool,
    steps: u64,
    cut: Option<(u64, Tear)>,
    off: bool,
    random: Dice,
}

/// A clone is the same card.
#[derive(Clone)]
pub struct Card(Rc<RefCell<Inner>>);

impl Card {
    #[must_use]
    pub fn new(disk: SparseDisk) -> Self {
        Self(Rc::new(RefCell::new(Inner { disk, dirty: true, steps: 0, cut: None, off: false, random: Dice(1) })))
    }

    /// A start of the device: what `f` does with the file system, which is not closed afterwards.
    ///
    /// # Errors
    /// Those of mounting.
    pub fn mounted<T>(&self, f: impl AsyncFnOnce(&mut Vol<'_>) -> T) -> Result<T, Error<HostError>> {
        let mut slots = vec![CacheSlot::EMPTY; 4];
        block_on(async {
            let mut vol = Volume::mount(self.clone(), &mut slots, MountOptions::default()).await?;
            if vol.is_read_only() && !self.is_off() {
                return Err(Error::ReadOnly);
            }
            Ok(f(&mut vol).await)
        })
    }
}

pub type Vol<'c> = Volume<'c, Card>;
/// The files of a card with what is in them, and the folders with nothing.
pub type Files = BTreeMap<String, Option<Vec<u8>>>;

impl Medium for Card {
    /// A block that is being written is lost, half there, or there.
    const TEARS: &'static [Tear] = &[Tear::None, Tear::Prefix, Tear::Whole];

    fn copy(&self) -> Self {
        let mut i = self.0.borrow_mut();
        if std::mem::take(&mut i.dirty) {
            // What was written becomes the part that all copies share.
            i.disk = std::mem::take(&mut i.disk).freeze();
        }
        let (disk, steps) = (i.disk.clone(), i.steps);
        Self(Rc::new(RefCell::new(Inner { disk, dirty: false, steps, cut: None, off: false, random: Dice(1) })))
    }
    fn steps(&self) -> u64 {
        self.0.borrow().steps
    }
    fn cut(&self, at: u64, tear: Tear, seed: u64) {
        let mut i = self.0.borrow_mut();
        (i.cut, i.random) = (Some((at, tear)), Dice(seed | 1));
    }
    fn is_off(&self) -> bool {
        self.0.borrow().off
    }
    fn power_on(&self) {
        let mut i = self.0.borrow_mut();
        (i.off, i.cut) = (false, None);
    }
}

#[allow(clippy::await_holding_refcell_ref, reason = "the disk never waits")]
impl BlockDevice for Card {
    type Error = HostError;

    async fn read(&mut self, lba: u32, to: &mut [Sector]) -> Result<(), HostError> {
        let mut i = self.0.borrow_mut();
        if i.off { Err(HostError::PowerCut) } else { i.disk.read(lba, to).await }
    }

    async fn write(&mut self, lba: u32, from: &[Sector]) -> Result<(), HostError> {
        let mut i = self.0.borrow_mut();
        let i = &mut *i;
        for (s, at) in from.iter().zip(lba..) {
            if i.off {
                return Err(HostError::PowerCut);
            }
            (i.steps, i.dirty) = (i.steps + 1, true);
            let tear = i.cut.filter(|c| c.0 == i.steps).map(|c| c.1);
            let mut now = *s;
            match tear {
                Some(Tear::None) => now = i.disk.sector(at),
                Some(Tear::Prefix | Tear::Scattered) => {
                    let n = (1 + i.random.below(127)) * 4;
                    now[n..].copy_from_slice(&i.disk.sector(at)[n..]);
                }
                Some(Tear::Whole) | None => {}
            }
            i.disk.write(at, &[now]).await?;
            if tear.is_some() {
                i.off = true;
                return Err(HostError::PowerCut);
            }
        }
        Ok(())
    }

    async fn sync(&mut self) -> Result<(), HostError> {
        if self.is_off() { Err(HostError::PowerCut) } else { Ok(()) }
    }

    fn sector_count(&self) -> u32 {
        self.0.borrow().disk.sector_count()
    }
}

/// Everything on the card but what `own` names. An error also if two files share blocks.
///
/// # Errors
/// What is broken.
pub async fn all(vol: &mut Vol<'_>, own: impl Fn(&str) -> bool) -> Result<Files, String> {
    let bad = |what: &str, e: Error<HostError>| format!("{what}: {e:?}");
    let (mut files, mut runs) = (Files::new(), Vec::new());
    let (mut open, mut e) = (vec![(String::new(), vol.root())], DirEntry::new());
    while let Some((path, mut at)) = open.pop() {
        while vol.read_dir(&mut at, &mut e).await.map_err(|e| bad(&path, e))? {
            let name = format!("{path}/{}", e.name());
            if e.is_dir() {
                open.push((name.clone(), vol.dir_cursor(&e).map_err(|e| bad(&name, e))?));
                if !own(&name) && files.insert(name.clone(), None).is_some() {
                    return Err(format!("{name} twice"));
                }
                continue;
            }
            let mut f = vol.open_entry(&e).map_err(|e| bad(&name, e))?;
            let mut data = vec![0; f.size() as usize];
            let n = vol.read_exact_or_eof(&mut f, &mut data).await.map_err(|e| bad(&name, e))?;
            if n < data.len() {
                return Err(format!("{name} ends after {n} of {} bytes", data.len()));
            }
            let mut it = vol.extents(&f);
            while let Some(x) = vol.next_extent(&mut it).await.map_err(|e| bad(&name, e))? {
                runs.push((x.lba, x.lba + x.sectors, name.clone()));
            }
            if !own(&name) && files.insert(name.clone(), Some(data)).is_some() {
                return Err(format!("{name} twice"));
            }
        }
    }
    runs.sort();
    match runs.windows(2).find(|w| w[0].1 > w[1].0) {
        Some(w) => Err(format!("{:?} and {:?} share blocks", w[0], w[1])),
        None => Ok(files),
    }
}

/// Writes a file, in place of one that is there.
///
/// # Errors
/// Those of the card.
pub async fn put(vol: &mut Vol<'_>, path: &str, data: &[u8]) -> Result<(), Error<HostError>> {
    let mut f = vol.open(path, OpenMode::Truncate).await?;
    vol.write(&mut f, data).await?;
    vol.close(f).await
}
