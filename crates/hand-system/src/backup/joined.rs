//! The backups, as the other services and the screens see them.

use super::restore::After;
use super::{About, Night, Outcome};
use crate::Joined;
use crate::bare::Rest;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::Notice;
use hand_apps::services::*;

impl<F: NorFlash, R: Rest> Joined<'_, F, R> {
    fn about(&self, kind: BackupKind) -> About {
        About {
            kind,
            at: if self.rest.knows_time() { self.rest.now().moment() } else { Moment::default() },
            version: self.rest.version().into(),
            counts: self.organiser.counts(),
            recovery: self.keeper.for_backup(),
        }
    }

    /// What is still in memory goes into the flash first.
    fn begin_backup(&mut self, kind: BackupKind) {
        self.keep();
        // If that fails, the owner hears of it as always.
        _ = self.organiser.save();
        let (about, stamp) = (self.about(kind), self.keeper.stamp());
        self.backups.make(about, stamp, self.ms, self.words);
    }

    /// Once a minute while nobody uses the device, which has not been touched
    /// for `still` minutes. True if there is work now: then it must not sleep.
    pub fn night(&mut self, still: u32) -> bool {
        if self.rest.pref(Pref::NightBackup) == 0 {
            return false;
        }
        let plays = self.music.track().is_some_and(|t| !t.paused);
        let battery = self.rest.battery();
        let night = Night {
            now: self.rest.knows_time().then(|| self.rest.now().moment()),
            still,
            on_usb: self.rest.on_usb(),
            percent: if battery.is_known() { battery.percent } else { 0 },
            is_busy: plays || self.card_held().is_some() || self.care.state().is_some(),
        };
        if self.backups.is_due(&night, self.ms, || self.keeper.stamp()) {
            self.begin_backup(BackupKind::Night);
        }
        self.backups.wants()
    }

    /// Whether whoever makes a backup should stop: it is that of the night, and
    /// the card is wanted for music, a recording, or a page that somebody has
    /// opened since. `used`: when the device was touched last, in milliseconds.
    #[must_use]
    pub fn backup_stops(&self, used: u64) -> bool {
        let sounds = self.music.track().is_some_and(|t| !t.paused) || self.dictaphone.is_busy();
        self.backups.can_wait() && (sounds || used > self.backups.since() && self.shows_card())
    }

    /// What became of an errand of [`Backups`](super::Backups). The screens
    /// should hear of the notice. True if the device has to restart now.
    pub fn backup_went(&mut self, done: Outcome) -> (Notice, bool) {
        let told = match &done {
            Outcome::Made(Ok(_)) if !self.backups.can_wait() => Notice::Told(self.words.backup_done),
            _ => Notice::Changed,
        };
        let again = matches!(done, Outcome::Made(Ok(_)));
        let restarts = self.backups.went(done, self.ms, self.words);
        if again {
            // The list is another one now.
            self.backups.look(self.keeper.stamp(), true);
        }
        (told, restarts)
    }

    /// The code for a backup of another lock was compared.
    pub(crate) fn backup_opened(&mut self) {
        if let Some(a) = self.keeper.take_adopted() {
            self.backups.opened(a.of, a.sheet, a.stamp);
        }
    }

    /// The stores are those of a backup, for the first time. Once at the start,
    /// after [`Joined::load`]; what it does is in flash when it returns.
    /// Doing it twice does no harm.
    pub fn after_restore(&mut self, after: &After) {
        self.organiser.clear_for_another(after.drop_sealed);
        self.rest.set_pref(Pref::Model, after.model);
        self.setting_changed();
        self.keep();
        _ = self.organiser.save();
        self.keeper.open_again(&mut self.organiser);
        self.care.tell(Notice::Told(self.words.restored));
    }
}

impl<F: NorFlash, R: Rest> Backups for Joined<'_, F, R> {
    fn has_backups(&self) -> bool {
        self.backups.works()
    }
    fn backup_state(&self) -> BackupState {
        self.backups.state()
    }
    fn look_for_backups(&mut self) {
        self.backups.look(self.keeper.stamp(), false);
    }
    fn backup(&self, i: usize) -> Option<BackupRow> {
        self.backups.row(i)
    }
    fn back_up(&mut self) {
        match self.card_held() {
            Some(why) => self.care.refuse(self.words.eject_held[why as usize]),
            None => self.begin_backup(BackupKind::ByHand),
        }
    }
    fn check_backup(&mut self, i: usize) {
        self.backups.check(i, self.keeper.stamp());
    }
    fn restore_backup(&mut self) {
        match self.card_held() {
            Some(why) => self.care.refuse(self.words.eject_held[why as usize]),
            None => {
                self.music.pause();
                self.keep();
                _ = self.organiser.save();
                let (about, stamp) = (self.about(BackupKind::Before), self.keeper.stamp());
                self.backups.restore(about, stamp, self.rest.pref(Pref::Model), self.words);
            }
        }
    }
    fn open_backup(&mut self, i: usize, code: &str, recovery: &str) {
        if let Some(b) = self.backups.recovery_of(i) {
            self.keeper.adopt(i, b, code, recovery);
        }
    }
    fn end_backup(&mut self) {
        self.backups.end();
    }
}
