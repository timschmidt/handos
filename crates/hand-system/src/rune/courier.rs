//! Apps and the card: a file becomes an app that waits for the owner, and an
//! app of the owner's becomes a file.
//!
//! A file is hostile until the owner says otherwise. It is read whole, into
//! memory of a fixed size, before anything looks into it; what is not right to
//! the last byte leaves nothing behind. The app that comes of it waits without
//! ever running, and only as long as the owner is at its page: whatever takes
//! them elsewhere, and a restart, deletes it for good.

use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::Notice;
use hand_apps::services::Arriving;
use hand_apps::strings::Strings;
use hand_fs::{BlockDevice, DirEntry, Error, OpenMode, Volume};
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::package::{self, BadPackage, FILE_MAX, Icon, Manifest, Package};
use hand_ui::{Str, text};

use super::Arrival;
use super::shelf::Shelf;
use crate::bare::Rest;
use crate::carry::trouble;
use crate::folder::{Path, find};
use crate::joined::Joined;
use crate::proof::write_all;

/// Where apps of the owner's go. Files opens them from anywhere.
const APPS: &str = "/Apps";
/// Files of one name that lie there beside each other.
const MOST: u32 = 99;

#[allow(clippy::large_enum_variant, reason = "there is one, in PSRAM")]
pub(super) enum Errand {
    /// The file with this place in a folder.
    Take { folder: Path, index: u32, name: Str<64> },
    /// The program.
    Give(u32),
}

#[derive(Default)]
pub(super) struct Courier {
    pub errand: Option<Errand>,
    pub state: Arriving,
}

impl Courier {
    /// Nobody waits for a file any more.
    pub fn forget(&mut self) {
        self.state = Arriving::Nothing;
        _ = self.errand.take_if(|e| matches!(e, Errand::Take { .. }));
    }

    /// There is another card, or none.
    pub fn set_card(&mut self, words: &'static Strings) {
        if self.errand.take().is_some_and(|e| matches!(e, Errand::Take { .. })) {
            self.state = Arriving::Refused(words.card_troubles[hand_apps::services::Trouble::Gone as usize]);
        }
    }
}

/// Text into a buffer of a fixed size.
struct Sheet<'a> {
    to: &'a mut [u8],
    len: usize,
}

impl core::fmt::Write for Sheet<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        self.to.get_mut(self.len..end).ok_or(core::fmt::Error)?.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// The whole file, or nothing. Its length is what it says and what it has.
async fn read_whole<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    e: &DirEntry,
    to: &mut [u8],
    s: &'static Strings,
) -> Result<usize, &'static str> {
    let why = |e: Error<D::Error>| s.card_troubles[trouble(&e) as usize];
    let size = usize::try_from(e.size()).ok().filter(|n| *n <= to.len()).ok_or(s.bad_app[2])?;
    let mut file = card.open_entry(e).map_err(why)?;
    let mut len = 0;
    while let Some(rest) = to.get_mut(len..size).filter(|r| !r.is_empty()) {
        match card.read(&mut file, rest).await.map_err(why)? {
            0 => return Err(s.bad_app[3]),
            n => len += n,
        }
    }
    Ok(len)
}

fn reason(e: BadPackage, s: &'static Strings) -> &'static str {
    s.bad_app[match e {
        BadPackage::NotAnApp => 0,
        BadPackage::TooNew => 1,
        BadPackage::TooLarge => 2,
        BadPackage::Damaged => 3,
        BadPackage::Line(_) => 4,
        BadPackage::Hidden => 5,
    }]
}

/// A name for a file, from that of an app.
fn file_name(name: &str) -> Str<32> {
    let mut to = Str::<32>::new();
    for c in name.chars() {
        to.push(if c.is_control() || "\"*/:<>?\\|".contains(c) { '-' } else { c });
    }
    let plain = to.trim_matches(['.', ' ']);
    if plain.is_empty() { "App".into() } else { plain.into() }
}

impl<F: NorFlash, R: Rest> Joined<'_, F, R> {
    /// What the owner has asked of the card for an app. True if it was
    /// something.
    pub(crate) async fn app_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let Some(errand) = self.rune.courier.errand.take() else { return false };
        match errand {
            Errand::Take { folder, index, name } => {
                let done = self.take_app(card, &folder, index, &name).await;
                self.rune.courier.state = done.map_or_else(Arriving::Refused, |()| Arriving::Nothing);
            }
            Errand::Give(id) => {
                let done = self.give_app(card, id).await;
                self.care.tell(done.map_or_else(Notice::Refused, |()| Notice::Told(self.words.app_saved)));
                self.folder.look_again();
            }
        }
        true
    }

    /// The buffer in which programs leave their state is free for a file.
    /// False if that is not possible now.
    pub(crate) fn borrow_buffer(&mut self) -> bool {
        let free = self.rune.keep(&mut self.organiser);
        if free {
            (self.rune.side.state_of, self.rune.side.state_len) = (0, 0);
        }
        free
    }

    async fn take_app<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        folder: &str,
        index: u32,
        name: &str,
    ) -> Result<(), &'static str> {
        let s = self.words;
        self.drop_visitors();
        if !self.borrow_buffer() {
            return Err(s.no_room_for_it);
        }
        let e = self.folder.scratch();
        find(card, folder, index, name, e).await.map_err(|e| s.card_troubles[trouble(&e) as usize])?;
        let len = read_whole(card, e, self.rune.side.state, s).await?;
        // From here on nothing waits, so the buffer is certain to come back.
        let state = core::mem::take(&mut self.rune.side.state);
        let done = match package::read(state.get(..len).unwrap_or(&[])) {
            Ok(p) => self.take_package(&p),
            Err(e) => Err(reason(e, s)),
        };
        self.rune.side.state = state;
        done
    }

    fn take_package(&mut self, p: &Package<'_>) -> Result<(), &'static str> {
        let (m, s) = (&p.manifest, self.words);
        // "All" is none of them, and what is unknown is a tool.
        let known = s.categories.iter().skip(1).position(|c| c.eq_ignore_ascii_case(&m.category));
        let new = Arrival {
            name: &m.name,
            source: p.source,
            icon: p.icon,
            category: known.map_or(3, |i| i as u8 + 1),
            uses: m.uses,
            // A file proves nothing, so nobody is named.
            from: Some(("", s.the_card)),
            package: &m.id,
            author: None,
        };
        match self.refuses(&new) {
            Some(why) => Err(why),
            None => self.receive_program(&new).map(|_| ()).ok_or(s.no_room_for_it),
        }
    }

    /// Apps from files wait only while the owner looks at them.
    pub(crate) fn drop_visitors(&mut self) {
        self.rune.drop_visitors(&mut self.organiser);
    }

    async fn give_app<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, id: u32) -> Result<(), &'static str> {
        let s = self.words;
        if !self.borrow_buffer() {
            return Err(s.not_stored);
        }
        let Self { rune, organiser, .. } = self;
        let (Some(p), Some(part)) = (rune.shelf.get(id).filter(|p| !p.head.foreign), rune.text(id)) else {
            return Err(s.card_troubles[hand_apps::services::Trouble::Gone as usize]);
        };
        let category = s.categories.get(usize::from(p.head.category)).copied().unwrap_or(s.categories[3]);
        let manifest = Manifest {
            id: package::id_of(&p.head.name),
            name: p.head.name.trim().into(),
            category: category.into(),
            version: 1,
            uses: Permissions(p.uses.0),
        };
        let (icon, name): (Option<Icon>, _) = (p.head.icon, file_name(&p.head.name));
        let to = &mut *rune.side.state;
        let len = Shelf::read(organiser, &part, |b| {
            let mut sheet = Sheet { to, len: 0 };
            let app = Package { manifest, icon, source: core::str::from_utf8(b).ok()? };
            app.write(&mut sheet).ok().map(|()| sheet.len)
        });
        let len = len.flatten().ok_or(s.bad_app[2])?;
        let file = rune.side.state.get(..len).unwrap_or(&[]);
        // What nobody could open again is not written.
        package::read(file).map_err(|e| reason(e, s))?;
        write(card, &name, file).await.map_err(|e| s.card_troubles[trouble(&e) as usize])
    }
}

/// A new file each time: what lies there may be somebody else's.
async fn write<D: BlockDevice>(card: &mut Volume<'_, D>, name: &str, bytes: &[u8]) -> Result<(), Error<D::Error>> {
    match card.create_dir(APPS).await {
        Ok(()) | Err(Error::AlreadyExists) => {}
        Err(e) => return Err(e),
    }
    for n in 1..=MOST {
        let path: Str<64> = if n == 1 { text!("{APPS}/{name}.rn") } else { text!("{APPS}/{name} {n}.rn") };
        let mut file = match card.open(&path, OpenMode::CreateNew).await {
            Ok(f) => f,
            Err(Error::AlreadyExists) => continue,
            Err(e) => return Err(e),
        };
        let mut done = write_all(card, &mut file, bytes).await;
        done = done.and(card.close(file).await);
        if done.is_ok() {
            done = card.flush().await;
        }
        if done.is_err() {
            // Half an app helps nobody.
            _ = card.remove(&path).await;
        }
        return done;
    }
    Err(Error::AlreadyExists)
}

const _: () = assert!(FILE_MAX >= super::STATE_MAX);
