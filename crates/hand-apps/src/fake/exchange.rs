//! A file that brings a little of everything, and whatever a scene lets happen.

use super::Fake;
use crate::services::*;

pub const FILE: Intake = Intake {
    name: hand_ui::Str::new(),
    counts: [212, 0, 3, 0],
    sealed: 0,
    new: 196,
    newer: 4,
    same: 12,
    kept: 1,
    left: 2,
    locked: 0,
    cut: 1,
};

impl CardRecords for Fake {
    fn exchange_state(&self) -> ExchangeState {
        self.exchange
    }
    fn look_into(&mut self, i: usize, _: bool) -> bool {
        let Some(f) = self.file(i).filter(|_| self.on_card()) else { return false };
        self.exchange = match f.name.ends_with(".hve") {
            true => ExchangeState::Sealed(f.name, false),
            false => ExchangeState::Found(Intake { name: f.name, ..FILE }),
        };
        true
    }
    fn unseal(&mut self, password: &str) {
        if let ExchangeState::Sealed(name, _) = self.exchange {
            let found = Intake { name, sealed: 12, new: 9, same: 3, ..Intake::default() };
            let right = password.len() >= SHORTEST_PASSWORD;
            self.exchange = if right { ExchangeState::Found(found) } else { ExchangeState::Sealed(name, true) };
        }
    }
    fn hand_out_vault(&mut self, _: &str) {
        let path = "HandOS/Export/Vault 2026-12-24.hve".into();
        self.exchange = ExchangeState::Written(Handed { path, count: 12, left: 0 });
    }
    fn take_in(&mut self) {
        if let ExchangeState::Found(x) = self.exchange {
            self.exchange = ExchangeState::Stored(x);
        }
    }
    fn to_hand_out(&self, what: Record) -> (u16, u16) {
        [(212, 3), (86, 0), (14, 1), (31, 2)][what as usize]
    }
    fn hand_out(&mut self, what: Record, _: bool) {
        let (count, _) = self.to_hand_out(what);
        let path = "HandOS/Export/Calendar 2026-12-24.ics".into();
        self.exchange = ExchangeState::Written(Handed { path, count, left: 0 });
    }
    fn end_exchange(&mut self) {
        self.exchange = ExchangeState::Rest;
    }
}
