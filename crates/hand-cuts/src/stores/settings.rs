//! `hand-settings`, which the settings, hosts, networks, keyboards and games lie in: single values.
use crate::chip::{Area, Chip};
use crate::flash::run;
use crate::{Dice, Medium, Store, Sum, Truth};
use embedded_storage_async::nor_flash::{NorFlash, NorFlashErrorKind, ReadNorFlash};
use hand_settings::Nor;
use std::collections::BTreeMap;

struct Whole(Area);

impl Nor for Whole {
    type Error = NorFlashErrorKind;
    async fn read(&mut self, at: u32, to: &mut [u8]) -> Result<(), Self::Error> {
        self.0.read(at, to).await
    }
    async fn program(&mut self, at: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        self.0.write(at, bytes).await
    }
    async fn erase(&mut self, at: u32) -> Result<(), Self::Error> {
        self.0.erase(at, at + hand_settings::SECTOR).await
    }
}

/// `N` sectors with room for `K` keys, of which `USED` are used.
pub struct Values<const N: usize, const K: usize, const USED: usize>;

impl<const N: usize, const K: usize, const USED: usize> Store for Values<N, K, USED> {
    type Medium = Chip;
    type State = BTreeMap<u16, Sum>;

    fn begin(dice: &mut Dice) -> (Self, Chip, Self::State) {
        let (chip, mut truth) = (Chip::new(N), Truth::new(BTreeMap::new()));
        for _ in 0..40 {
            Self.work(&chip, dice, &mut truth);
        }
        (Self, chip, truth.sure)
    }

    fn work(&mut self, m: &Chip, dice: &mut Dice, truth: &mut Truth<Self::State>) {
        let Ok(mut s) = run(hand_settings::Store::<_, N, K>::mount(Whole(m.whole()))) else { return };
        for _ in 0..3 {
            let (key, mut next) = (dice.below(USED) as u16 * 0x101, truth.sure.clone());
            // All of them have to fit into a sector, and the new one beside the old one.
            let long = [4, 20, 3800 / (USED + 1) - 16][dice.below(3)];
            let value: Vec<u8> = (0..dice.below(long + 1)).map(|_| dice.next() as u8).collect();
            let done = if dice.below(5) == 0 {
                next.remove(&key);
                run(s.remove(key))
            } else {
                next.insert(key, Sum::of(&value));
                run(s.set(key, &value))
            };
            if truth.one(next, done).is_none() || m.is_off() {
                return;
            }
        }
    }

    fn read(&mut self, m: &Chip) -> Result<Self::State, String> {
        let mut s = run(hand_settings::Store::<_, N, K>::mount(Whole(m.whole()))).map_err(|e| format!("{e:?}"))?;
        let (keys, mut buf) = (s.keys().collect::<Vec<_>>(), [0; hand_settings::MAX_VALUE]);
        let mut all = BTreeMap::new();
        for key in keys {
            let n = run(s.get(key, &mut buf)).map_err(|e| format!("{key:x}: {e:?}"))?.ok_or("a key without a value")?;
            all.insert(key, Sum::of(&buf[..n]));
        }
        Ok(all)
    }
}
