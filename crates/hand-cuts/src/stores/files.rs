//! Files on a memory card, in all four file systems. A file is confirmed when it is closed and the card flushed.
use crate::card::{self, Card, Vol, all, put};
use crate::{Dice, Sum, Truth};
use hand_fs::FsKind::{ExFat, Fat12, Fat16, Fat32};
use hand_fs::host::{HostError, blank};
use hand_fs::{Error, FsKind, OpenMode};
use std::fmt::Debug;

/// Each with blocks for a cluster, and MB.
const KINDS: [(FsKind, u32, u32); 4] = [(Fat12, 1, 1), (Fat16, 2, 8), (Fat32, 1, 34), (ExFat, 1, 4)];

/// All that is on the card.
#[derive(Clone, Default, PartialEq)]
pub struct Tree(pub card::Files);

impl Debug for Tree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.0.iter().map(|(n, d)| (n, d.as_ref().map(Sum::of)))).finish()
    }
}

/// What may be half done in a file when the power goes.
#[derive(Clone, Copy, PartialEq)]
enum Half {
    /// Nothing: the file system promises the old state or the new one.
    Never,
    /// It becomes longer, and what it had stays.
    Grows,
    /// It was emptied, and is written anew.
    Anew,
    /// It is written over in its place.
    Over,
}

pub struct Files<const KIND: usize>(Half);

/// This program's own folder, and the note that `rename` keeps there.
fn own(path: &str) -> bool {
    path.starts_with("/.handos")
}

fn bytes(dice: &mut Dice, most: usize) -> Vec<u8> {
    (0..1 + dice.below(most)).map(|_| dice.next() as u8).collect()
}

async fn change(vol: &mut Vol<'_>, path: &str, at: u64, data: &[u8]) -> Result<(), Error<HostError>> {
    let mut f = vol.open(path, OpenMode::ReadWrite).await?;
    f.set_position(at);
    vol.write(&mut f, data).await?;
    vol.close(f).await
}

async fn shorten(vol: &mut Vol<'_>, path: &str, len: u64) -> Result<(), Error<HostError>> {
    let mut f = vol.open(path, OpenMode::ReadWrite).await?;
    vol.set_len(&mut f, len).await?;
    vol.close(f).await
}

impl<const KIND: usize> Files<KIND> {
    async fn step(&mut self, vol: &mut Vol<'_>, dice: &mut Dice, truth: &mut Truth<Tree>) -> Option<()> {
        let old = &truth.sure.0;
        let mut next = old.clone();
        let files: Vec<&String> = old.iter().filter(|f| f.1.is_some()).map(|f| f.0).collect();
        let dirs: Vec<&String> = old.iter().filter(|f| f.1.is_none()).map(|f| f.0).collect();
        let empty = dirs.iter().find(|d| !old.keys().any(|k| k.starts_with(&format!("{d}/"))));
        let some = files.get(dice.below(files.len())).map(|f| (*f).clone());
        let folder = dirs.get(dice.below(dirs.len() + 1)).map_or("", |d| d.as_str());
        let new = format!("{folder}/{} {}.dat", ["take", "Aufnahme – längerer Name"][dice.below(2)], dice.below(90));
        let many = files.len() > 9;
        self.0 = Half::Never;
        let done = match (dice.below(12), some) {
            (_, Some(f)) if many => {
                next.remove(&f);
                vol.remove(&f).await
            }
            (0, Some(f)) => {
                next.remove(&f);
                vol.remove(&f).await
            }
            (1 | 2, Some(f)) => {
                // Also over one that is there.
                let to = if dice.below(3) == 0 { files[dice.below(files.len())].clone() } else { new };
                if to == f {
                    return Some(());
                }
                let data = next.remove(&f).expect("it is there");
                next.insert(to.clone(), data);
                vol.rename(&f, &to).await
            }
            (3..6, Some(f)) => {
                self.0 = Half::Grows;
                let data = bytes(dice, 2500);
                let all = next.get_mut(&f)?.as_mut()?;
                let at = all.len() as u64;
                all.extend(&data);
                change(vol, &f, at, &data).await
            }
            (6, Some(f)) => {
                self.0 = Half::Over;
                let all = next.get_mut(&f)?.as_mut()?;
                let at = dice.below(all.len());
                let data = bytes(dice, (all.len() - at).max(1));
                let n = data.len().min(all.len() - at);
                all[at..at + n].copy_from_slice(&data[..n]);
                change(vol, &f, at as u64, &data[..n]).await
            }
            (7, Some(f)) => {
                let all = next.get_mut(&f)?.as_mut()?;
                all.truncate(dice.below(all.len() + 1));
                shorten(vol, &f, all.len() as u64).await
            }
            (8, Some(f)) => {
                self.0 = Half::Anew;
                let data = bytes(dice, 4000);
                next.insert(f.clone(), Some(data.clone()));
                put(vol, &f, &data).await
            }
            (9, _) if dirs.len() < 3 => {
                let path = format!("{folder}/Folder {}", dice.below(50));
                if next.insert(path.clone(), None).is_some() {
                    return Some(());
                }
                vol.create_dir(&path).await
            }
            (10, _) if empty.is_some() => {
                let path = (*empty?).clone();
                next.remove(&path);
                vol.remove(&path).await
            }
            _ => {
                self.0 = Half::Anew;
                let data = bytes(dice, 6000);
                next.insert(new.clone(), Some(data.clone()));
                put(vol, &new, &data).await
            }
        };
        let done = match done {
            Ok(()) => vol.flush().await,
            e => e,
        };
        truth.one(Tree(next), done)
    }
}

impl<const KIND: usize> crate::Store for Files<KIND> {
    type Medium = Card;
    type State = Tree;

    fn begin(dice: &mut Dice) -> (Self, Card, Tree) {
        let (kind, cluster, mb) = KINDS[KIND];
        let (card, mut s) = (Card::new(blank(kind, cluster, mb << 11)), Self(Half::Never));
        let mut truth = Truth::new(Tree::default());
        for _ in 0..8 {
            s.work(&card, dice, &mut truth);
        }
        (s, card, truth.sure)
    }

    fn work(&mut self, m: &Card, dice: &mut Dice, truth: &mut Truth<Tree>) {
        _ = m.mounted(async |vol| {
            for _ in 0..3 {
                if self.step(vol, dice, truth).await.is_none() {
                    return;
                }
            }
        });
    }

    fn read(&mut self, m: &Card) -> Result<Tree, String> {
        m.mounted(async |vol| all(vol, own).await.map(Tree)).map_err(|e| format!("{e:?}"))?
    }

    fn fits(&self, now: &Tree, truth: &Truth<Tree>) -> bool {
        let (sure, now) = (&truth.sure.0, &now.0);
        now == sure
            || truth.maybe.iter().any(|next| {
                let next = &next.0;
                // Besides the one file all is as before.
                let same = now.keys().all(|n| sure.contains_key(n) || next.contains_key(n))
                    && sure.iter().all(|(n, d)| next.get(n) != Some(d) || now.get(n) == Some(d));
                let part = |(n, to): (&String, &Option<Vec<u8>>)| {
                    let (old, is) = (sure.get(n).cloned().flatten().unwrap_or_default(), now.get(n));
                    let (Some(Some(is)), Some(to)) = (is, to) else {
                        return is == sure.get(n) || is == Some(to);
                    };
                    let least = if self.0 == Half::Anew { 0 } else { old.len() };
                    (least..=to.len().max(old.len())).contains(&is.len())
                        && is.iter().enumerate().all(|(i, b)| Some(b) == to.get(i) || Some(b) == old.get(i))
                };
                now == next || self.0 != Half::Never && same && next.iter().all(part)
            })
    }
}
