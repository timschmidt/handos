//! Two computers, and whatever a scene lets them want.

use super::Fake;
use crate::services::*;

/// What a sync shows. Public so that a test can put it into any state.
pub struct Sync {
    pub list: [Option<Computer>; 4],
    pub page: Pairing,
    /// The next code.
    pub code: u32,
    pub asked: Option<Asked>,
    /// The last answer: yes, and with private entries.
    pub answer: Option<(bool, bool)>,
    pub guest: Option<ComputerName>,
    pub receiving: Option<Receiving>,
    pub news: Option<SyncNews>,
}

impl Sync {
    pub(super) fn new() -> Self {
        let one = |n: u8, name: &str, paired, last| {
            let paired = Moment { day: paired, minute: 720 };
            Some(Computer { id: [n; 16], name: name.into(), paired, last })
        };
        let wednesday = Moment { day: day_number(2026, 12, 23), minute: 21 * 60 + 14 };
        let list = [
            one(1, "workbench", day_number(2026, 12, 12), wednesday),
            one(2, "attic-pc", day_number(2026, 12, 20), Moment::default()),
            None,
            None,
        ];
        Self {
            list,
            page: Pairing::Off,
            code: 482_913,
            asked: None,
            answer: None,
            guest: None,
            receiving: None,
            news: None,
        }
    }

    /// The first computer wants something.
    pub fn ask(&mut self, wants: Wants) {
        let number = self.asked.map_or(0, |a| a.number) + 1;
        let paired = Moment { day: day_number(2026, 12, 12), minute: 720 };
        self.asked = Some(Asked { number, name: "workbench".into(), paired, wants });
    }

    fn next_code(&mut self) {
        self.page = Pairing::Code(hand_ui::text!("{:06}", self.code));
        self.code = (self.code + 271_828) % 1_000_000;
    }
}

impl Computers for Fake {
    fn has_sync(&self) -> bool {
        true
    }
    fn computer(&self, i: usize) -> Option<Computer> {
        self.sync.list.iter().flatten().nth(i).copied()
    }
    fn remove_computer(&mut self, id: &[u8; 16]) -> bool {
        self.sync.list.iter_mut().filter(|c| c.is_some_and(|c| c.id == *id)).for_each(|c| *c = None);
        true
    }
    fn show_pairing(&mut self, on: bool) {
        match (on, self.sync.page) {
            (true, Pairing::Off) => self.sync.next_code(),
            (false, _) => self.sync.page = Pairing::Off,
            _ => {}
        }
    }
    fn pairing(&self) -> Pairing {
        self.sync.page
    }
    fn new_code(&mut self) {
        self.sync.next_code();
    }
    fn syncing(&self) -> Option<ComputerName> {
        self.sync.guest
    }
    fn asked(&self) -> Option<Asked> {
        self.sync.asked
    }
    fn answer_computer(&mut self, number: u32, yes: bool, private: bool) {
        if self.sync.asked.take_if(|a| a.number == number).is_some() {
            self.sync.answer = Some((yes, private));
        }
    }
    fn receiving(&self) -> Option<Receiving> {
        self.sync.receiving
    }
    fn stop_files(&mut self) {
        self.sync.receiving = None;
    }
    fn sync_news(&mut self) -> Option<SyncNews> {
        self.sync.news.take()
    }
}
