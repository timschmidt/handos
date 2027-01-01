//! The way along a chain of clusters, for files and folders. A chain is what the card says it is: it can go in a
//! circle, and one that is sound can have millions of links. So whoever goes along one finds out about a circle
//! (Brent's way, which takes one number), and the volume keeps a few places on long ways, so that the same way is not
//! gone twice.

use crate::block::BlockDevice;
use crate::volume::{FsKind, Link, Volume};
use crate::{Error, Result};

/// A place on a chain.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Place {
    /// The chain's first cluster; 0: no place at all.
    pub first: u32,
    /// How many links it is from there.
    pub idx: u32,
    pub cluster: u32,
    /// So many clusters in front of this one are in front of it on the card too.
    pub run: u32,
    /// The cluster at the last power of two on the way, 0 if not known. Who comes there again goes in a circle.
    pub seen: u32,
    /// Sectors of the table that were read on the way here, as far as it was gone in one go.
    pub loads: u32,
}

/// Links that somebody who goes back a little has to go again at most.
const BACK: u32 = 256;
/// What a sector of the FAT costs, in links of one that is in the cache.
const LOAD: u32 = 128;
/// A way that cost so much is worth remembering.
const DEAR: u32 = 8 * LOAD;
/// What a step may cost: some 30 to 50 ms, for a card gives a sector in 0.6 ms.
pub(crate) const STRETCH: u32 = 60 * LOAD;
/// What the way to a place in a folder may cost: 2.5 s. The largest folder of a FAT card on the smallest clusters needs
/// less, however scattered it is.
pub(crate) const FAR: u32 = 4200 * LOAD;
/// A way with more sectors of the table than this is given up as damaged. 4 GB in one piece on the smallest clusters
/// take half of it; a file can be made in which each link is in another sector than the last.
const HOPELESS: u32 = 1 << 17;

impl Place {
    pub const NONE: Place = Place { first: 0, idx: 0, cluster: 0, run: 0, seen: 0, loads: 0 };

    pub fn start(first: u32) -> Place {
        Place { first, cluster: first, ..Place::NONE }
    }

    /// Goes to the next cluster. False if the chain has been there.
    #[must_use]
    pub fn step(&mut self, next: u32) -> bool {
        self.run = if next == self.cluster.wrapping_add(1) { self.run + 1 } else { 0 };
        (self.idx, self.cluster) = (self.idx + 1, next);
        if next == self.first || next == self.seen {
            return false;
        }
        if self.idx.is_power_of_two() {
            self.seen = next;
        }
        true
    }
}

impl<D: BlockDevice> Volume<'_, D> {
    /// Goes along the chain up to its link `to`, which is not before `p`. False if the chain ends before that.
    /// [`Error::Again`] once it cost more than `most`; `p` is as far as it came then, and after an error of the card.
    /// `knows`: the chain is as it was since the last [`Volume::cut`], and is somebody's. Only then the places that the
    /// volume keeps are good for it, and it for them.
    pub(crate) async fn follow(&mut self, p: &mut Place, to: u32, knows: bool, most: u32) -> Result<bool, D::Error> {
        if knows && to > p.idx + 1 {
            // Also one where `p` is already: it says what the way there has cost.
            let known = self.marks.iter().enumerate();
            let known = known.filter(|(_, m)| m.first == p.first && m.idx >= p.idx && m.idx <= to);
            if let Some((i, m)) = known.max_by_key(|(_, m)| m.idx) {
                *p = *m;
                self.marks[..=i].rotate_right(1);
            }
        }
        let (from, before, reads) = (p.idx, p.loads, self.cache.reads);
        let mut near = None;
        while p.idx < to {
            let loads = self.cache.reads.wrapping_sub(reads);
            p.loads = before.saturating_add(loads);
            if p.loads > HOPELESS {
                return Err(Error::Corrupt);
            }
            if loads.saturating_mul(LOAD).saturating_add(p.idx - from) > most {
                if knows {
                    self.remember(from, *p);
                }
                return Err(Error::Again);
            }
            let next = match self.fat_get(p.cluster).await {
                Ok(Link::Next(n)) => n,
                Ok(Link::End) => return Ok(false),
                Ok(Link::Free | Link::Bad) => return Err(Error::Corrupt),
                Err(e) => {
                    // Whoever tries again need not begin again.
                    if knows {
                        self.remember(from, *p);
                    }
                    return Err(e);
                }
            };
            if !p.step(next) {
                return Err(Error::Corrupt);
            }
            if to - p.idx == BACK {
                near = Some(*p);
            }
        }
        let cost = self.cache.reads.wrapping_sub(reads).saturating_mul(LOAD).saturating_add(to - from);
        if let Some(near) = near.filter(|_| knows && cost >= DEAR) {
            self.remember(from, near);
        }
        Ok(true)
    }

    /// Keeps a place, instead of the one at `from` on the same chain, where the way to it began.
    fn remember(&mut self, from: u32, p: Place) {
        if p.idx <= from {
            return;
        }
        let same = self.marks.iter().position(|m| m.first == p.first && m.idx == from);
        let i = same.unwrap_or(self.marks.len() - 1);
        self.marks[..=i].rotate_right(1);
        self.marks[0] = p;
    }

    /// A chain becomes shorter, or is no more. Others get its clusters, while somebody may still have it open and find
    /// anything there: a place that was kept for the one must not be taken for one of the other.
    pub(crate) fn cut(&mut self) {
        self.marks = [Place::NONE; 4];
        self.endless = None;
        self.cuts = self.cuts.saturating_add(1);
    }

    /// Whether nothing was cut since then. After very many times nobody can say.
    pub(crate) fn knows(&self, cuts: u16) -> bool {
        cuts == self.cuts && cuts != u16::MAX
    }

    /// Goes on from `p` as long as the clusters lie one after the other, but not into another sector of the FAT and not
    /// beyond `len` links.
    pub(crate) async fn run_from(&mut self, mut p: Place, len: u32) -> Result<Place, D::Error> {
        let sector = self.fat_sector(p.cluster);
        while p.idx + 1 < len && self.fat_sector(p.cluster) == sector {
            let mut q = p;
            // What is wrong with the next cluster is for the one who goes there.
            match self.fat_get(p.cluster).await? {
                Link::Next(n) if n == p.cluster + 1 && q.step(n) => p = q,
                _ => break,
            }
        }
        Ok(p)
    }

    /// Which sector of the FAT has the link of `c`: the first of two where one of FAT12 lies in both.
    pub(crate) fn fat_sector(&self, c: u32) -> u32 {
        match self.g.kind {
            FsKind::Fat12 => (c + c / 2) / 512,
            FsKind::Fat16 => c / 256,
            FsKind::Fat32 | FsKind::ExFat => c / 128,
        }
    }
}
