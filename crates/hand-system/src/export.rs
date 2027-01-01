//! New files on the card, from what is in the device: apps and contacts.

use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::Notice;
use hand_apps::services::Trouble;
use hand_fs::{BlockDevice, Error, OpenMode, Volume};
use hand_ui::{Str, text};

use crate::bare::Rest;
use crate::carry::trouble;
use crate::joined::Joined;
use crate::proof::write_all;

/// Where contacts go.
const CONTACTS: &str = "/Contacts";
/// Files of one name that lie in a folder beside each other.
const MOST: u32 = 99;

/// Text into a buffer of a fixed size.
pub(crate) struct Written<'a> {
    to: &'a mut [u8],
    len: usize,
}

impl<'a> Written<'a> {
    pub fn new(to: &'a mut [u8]) -> Self {
        Self { to, len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }
}

impl core::fmt::Write for Written<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        self.to.get_mut(self.len..end).ok_or(core::fmt::Error)?.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// A name for a file, from that of what is in it; `empty` if nothing is left.
pub(crate) fn file_name(name: &str, empty: &str) -> Str<32> {
    let mut to = Str::<32>::new();
    for c in name.chars() {
        to.push(if c.is_control() || "\"*/:<>?\\|".contains(c) { '-' } else { c });
    }
    let plain = to.trim_matches(['.', ' ']);
    if plain.is_empty() { empty.into() } else { plain.into() }
}

/// A new file each time: what lies there may be somebody else's.
pub(crate) async fn write_new<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    folder: &str,
    name: &str,
    ending: &str,
    bytes: &[u8],
) -> Result<(), Error<D::Error>> {
    match card.create_dir(folder).await {
        Ok(()) | Err(Error::AlreadyExists) => {}
        Err(e) => return Err(e),
    }
    for n in 1..=MOST {
        let path: Str<64> =
            if n == 1 { text!("{folder}/{name}.{ending}") } else { text!("{folder}/{name} {n}.{ending}") };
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
            // Half of it helps nobody.
            _ = card.remove(&path).await;
        }
        return done;
    }
    Err(Error::AlreadyExists)
}

impl<F: NorFlash, R: Rest> Joined<'_, F, R> {
    /// Writes the contact that the owner wants to have on the card. True if
    /// there was one.
    pub(crate) async fn contact_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let Some(id) = self.contact_out.take() else { return false };
        let s = self.words;
        let done = match self.organiser.contact_file(id) {
            Some((name, file)) => {
                let name = file_name(&name, s.contact);
                write_new(card, CONTACTS, &name, "vcf", file).await.map_err(|e| trouble(&e))
            }
            // Deleted or locked meanwhile.
            None => Err(Trouble::Gone),
        };
        self.care.tell(match done {
            Ok(()) => Notice::Told(s.contact_saved),
            Err(e) => Notice::Refused(s.card_troubles[e as usize]),
        });
        self.folder.look_again();
        true
    }
}
