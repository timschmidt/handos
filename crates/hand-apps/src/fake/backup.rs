//! Three backups of a card, and whatever a scene lets happen to them.

use super::Fake;
use crate::services::*;
use hand_ui::Str;

/// What the pages show. Public so that a test can put it into any state.
pub struct Copies {
    pub list: [Option<BackupRow>; 6],
    pub state: BackupState,
    /// The one that was chosen last, and whether it was agreed to.
    pub chosen: Option<(usize, bool)>,
    /// What was typed for one of another lock.
    pub code: Option<(usize, Str<32>, Str<48>)>,
}

impl Copies {
    pub(super) fn new() -> Self {
        let one = |day: u8, minute: u16, kind| {
            let at = Moment { day: day_number(2026, 12, day), minute };
            let (counts, version) = ([212, 86, 14, 31], "0.1.0".into());
            Some(BackupRow { at, kind, own: Some(true), by_code: true, counts, version, fit: BackupFit::Good })
        };
        let list = [
            one(24, 184, BackupKind::Night),
            one(23, 1275, BackupKind::ByHand),
            one(23, 181, BackupKind::Night),
            one(20, 196, BackupKind::Night).map(|b| BackupRow { own: Some(false), ..b }),
            None,
            None,
        ];
        Self { list, state: BackupState::Rest, chosen: None, code: None }
    }
}

impl Backups for Fake {
    fn has_backups(&self) -> bool {
        true
    }
    fn backup_state(&self) -> BackupState {
        self.copies.state
    }
    fn look_for_backups(&mut self) {}
    fn backup(&self, i: usize) -> Option<BackupRow> {
        self.copies.list.get(i).copied().flatten().filter(|_| self.card)
    }
    fn back_up(&mut self) {
        self.copies.state = BackupState::Making(0);
    }
    fn check_backup(&mut self, i: usize) {
        (self.copies.chosen, self.copies.state) = (Some((i, false)), BackupState::Checking(0));
    }
    fn restore_backup(&mut self) {
        if let Some(c) = &mut self.copies.chosen {
            (c.1, self.copies.state) = (true, BackupState::Preparing(0));
        }
    }
    fn open_backup(&mut self, i: usize, code: &str, recovery: &str) {
        self.copies.code = Some((i, code.into(), recovery.into()));
        // The answer is that for any code.
        self.try_code(Lock::Notes, code);
        if self.check() == Check::Right {
            self.check_backup(i);
        }
    }
    fn end_backup(&mut self) {
        if matches!(self.copies.state, BackupState::Checked | BackupState::Failed(_)) {
            self.copies.state = BackupState::Rest;
        }
    }
}
