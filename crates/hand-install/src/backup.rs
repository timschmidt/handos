//! The file with a copy of the whole flash.
//!
//! It begins with the 16 MB as they are, so any other tool can write it back too: its first 16,777,216 bytes are what
//! belongs at 0. Behind them is one sector that says whether the copy is whole and which device it is from.
//!
//! | offset behind the 16 MB | size | field |
//! |---|---|---|
//! | 0 | 16 | `HandOS copy 1`, a line feed, two zeros |
//! | 16 | 32 | SHA-256 of the 16 MB |
//! | 48 | 16 | salt, random |
//! | 64 | 32 | SHA-256 of the 16 bytes above, the salt and the chip's address |
//! | 96 | 32 | SHA-256 of all before |
//! | 128 | | zeros |
//!
//! The chip's address (MAC) itself is not in there: Wi-Fi and Bluetooth show it to everybody nearby, so a file that
//! somebody hands on would say whose device it was from. The hash with its salt serves to compare, and no more. It hides
//! the address from a glance, not from somebody who tries all of them: half of an address is the maker's, and of the
//! rest there are 16 million.
use sha2::{Digest, Sha256};

use crate::map::{self, FLASH, SECTOR};
use crate::rom::Mac;
use crate::stop::Stop;

const MAGIC: &[u8; 16] = b"HandOS copy 1\n\0\0";
const LEN: usize = FLASH as usize;
/// A whole file of ours.
pub const FILE: usize = LEN + SECTOR as usize;

fn sha(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    parts.iter().for_each(|p| h.update(p));
    h.finalize().into()
}

fn owner(salt: &[u8], mac: Mac) -> [u8; 32] {
    sha(&[MAGIC, salt, &mac.0])
}

/// Makes the file of `data`, the whole flash.
pub fn seal(data: &mut Vec<u8>, salt: [u8; 16], mac: Mac) {
    assert_eq!(data.len(), LEN);
    let mut end = [&MAGIC[..], &sha(&[data]), &salt, &owner(&salt, mac)].concat();
    end.extend(sha(&[&end]));
    end.resize(SECTOR as usize, 0);
    data.extend(end);
}

/// Where a copy is from, as far as it can be told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    ThisDevice,
    AnotherDevice,
    /// Made by another program, which does not say.
    Unknown,
}

/// Looks through a file. It has to be whole, and to hold something that a chip like this one could start.
pub fn open(file: &[u8], mac: Mac) -> Result<From, Stop> {
    let from = match file.len() {
        LEN => From::Unknown,
        FILE => {
            let (data, end) = file.split_at(LEN);
            let good = end[..16] == *MAGIC
                && end[96..128] == sha(&[&end[..96]])
                && end[128..].iter().all(|b| *b == 0)
                && end[16..48] == sha(&[data]);
            if !good {
                return Err(Stop::BackupDamaged);
            }
            if end[64..96] == owner(&end[48..64], mac) { From::ThisDevice } else { From::AnotherDevice }
        }
        _ => return Err(Stop::BackupLength),
    };
    // One of ours was read from a device as it was. Whatever is in it, that device had it.
    if from == From::Unknown {
        let table = &file[map::TABLE.at as usize..][..map::TABLE_LEN];
        let app = |a: &map::Area| crate::rules::is_whole_image(&file[a.at as usize..][..a.len as usize]);
        let loader = crate::rules::is_whole_image(&file[..map::LOADER.len as usize]);
        if !loader || !map::apps(table).iter().any(app) {
            return Err(Stop::BackupEmpty);
        }
    }
    Ok(from)
}
