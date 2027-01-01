//! A new HandOS from a server: what it has to offer, and the file, onto the
//! card. From there it is installed like one that somebody has put there.
//!
//! What counts are the signatures (`hand-update`), so the server needs no
//! trust. The first small file, a [`Poster`], says version, size and what is
//! new, and the SHA-256 of the large one, so a download can be told from
//! damage before anybody is asked about it. The right to install hangs on the
//! update file's own header, which is checked later and by others.
//!
//! Why not straight into the free slot: the part for apps follows from the
//! same file after a restart, the card can go on with a broken download for
//! days, and the version that one could go back to stays until the owner has
//! said yes.

use embedded_nal_async::{Dns, TcpConnect};
use hand_update::{POSTER_MAX, Poster, PublicKey};

use crate::Error;
use crate::http::{Client, Get};
use crate::maps::{Card, Whole, fetch};
use crate::tiles::Purpose::Keep;
use crate::url::{MAX, Text, Url, join};

/// Reads the poster at `url` into `room`, [`POSTER_MAX`] bytes, and gives it
/// with its notes.
///
/// # Errors
/// [`Error::Update`] if it is signed by none of `keys`, damaged, or for
/// another board.
pub async fn look<'a, 'r, T: TcpConnect + 'a, D: Dns>(
    client: &mut Client<'a, T, D>,
    url: &str,
    keys: &[PublicKey],
    board: u32,
    room: &'r mut [u8],
) -> Result<(Poster, &'r str), Error> {
    let room = room.get_mut(..POSTER_MAX).ok_or(Error::Memory)?;
    let n = {
        let mut reply = client.get(&Get::new(url, Keep).up_to(POSTER_MAX as u64)).await?;
        reply.read_all(room).await?.len()
    };
    Poster::open(&room[..n], keys, board).map_err(Error::Update)
}

/// Where the file of a poster lies: beside it.
pub fn file_url(poster_url: &str, poster: &Poster) -> Result<Text<MAX>, Error> {
    use core::fmt::Write;
    let mut name = Text::<24>::new();
    write!(name, "handos-{}.hup", poster.build).map_err(|_| Error::Address)?;
    join(&Url::parse(poster_url)?, name.as_str())
}

/// Loads the file of this poster onto the card. It goes on after any break,
/// as [`maps::download`](crate::maps::download) does.
pub async fn load<'a, T: TcpConnect + 'a, D: Dns>(
    client: &mut Client<'a, T, D>,
    poster_url: &str,
    poster: &Poster,
    card: &mut impl Card,
    buf: &mut [u8],
    progress: impl FnMut(u64),
) -> Result<(), Error> {
    let url = file_url(poster_url, poster)?;
    // A server that is published anew gives the same file another mark, and a
    // download would begin again for nothing. The hash tells.
    let whole = Whole { url: url.as_str(), bytes: poster.file_len, sha256: poster.sha256, marked: false };
    fetch(client, &whole, card, buf, |_| true, progress).await
}
