//! Firmware from a server that the owner set; there is no default. The file
//! is the one that `cargo xtask sign` makes. What counts is its signature
//! (`hand-update`), so the server needs no trust and may even be one without
//! encryption nearby.

use embedded_nal_async::{Dns, TcpConnect};
use embedded_storage_async::nor_flash::NorFlash;
use hand_update::{BOARD_T_DECK_PRO, HEADER_LEN, Header, Installer, Verified};

use crate::Error;
use crate::http::{Client, Get, MAX_TAG};
use crate::tiles::Purpose::Keep;
use crate::url::Text;

/// A signed update that lies on the server.
#[derive(Clone, Debug)]
pub struct Offer {
    pub header: Header,
    tag: Text<MAX_TAG>,
}

impl Offer {
    /// Whether it is newer than the running build. An older one can be
    /// installed too, if the owner wants to go back.
    pub fn is_newer(&self, running: u32) -> bool {
        self.header.build > running
    }
}

/// Look for an update at `url`. Reads only its header.
pub async fn look<'a, T: TcpConnect + 'a, D: Dns>(
    client: &mut Client<'a, T, D>,
    url: &str,
    keys: &[[u8; 32]],
) -> Result<Offer, Error> {
    let mut head = [0; HEADER_LEN];
    let mut reply = client.get(&Get::new(url, Keep).range(0, Some(HEADER_LEN as u64))).await?;
    let n = reply.read_all(&mut head).await?.len();
    let header = Header::open(&head[..n], keys, BOARD_T_DECK_PRO).map_err(Error::Update)?;
    // Wrong here is wrong for every device, so say it before the download.
    let len = HEADER_LEN as u64 + u64::from(header.image_len);
    if reply.answer.total.is_some_and(|t| t != len) {
        return Err(Error::Damaged);
    }
    Ok(Offer { header, tag: reply.answer.tag })
}

/// Load the image into the slot of `installer`, which was made with
/// `offer.header`, and read it back. After an error for which
/// [`Error::passes`] says yes, call again with the same installer: it goes on
/// where it was. `progress` hears of every step ([`Installer::permille`]).
///
/// The result is what the function that switches slots asks for.
pub async fn load<'a, T: TcpConnect + 'a, D: Dns, F: NorFlash>(
    client: &mut Client<'a, T, D>,
    url: &str,
    offer: &Offer,
    installer: &mut Installer<'_>,
    flash: &mut F,
    mut progress: impl FnMut(u16),
) -> Result<Verified, Error> {
    if *installer.header() != offer.header {
        return Err(Error::Changed);
    }
    let len = offer.header.image_len;
    if installer.received() < len {
        let from = HEADER_LEN as u64 + u64::from(installer.received());
        let left = u64::from(len - installer.received());
        let get = Get::new(url, Keep).range(from, Some(left)).tag(offer.tag.as_str());
        let mut reply = client.get(&get).await?;
        let mut piece = [0; 1024];
        while installer.received() < len {
            let n = reply.read(&mut piece).await?;
            if n == 0 {
                return Err(Error::Cut);
            }
            let at = installer.received();
            installer.write(flash, at, &piece[..n]).await.map_err(Error::Update)?;
            progress(installer.permille());
        }
    }
    loop {
        if let Some(done) = installer.verify(flash).await.map_err(Error::Update)? {
            progress(1000);
            return Ok(done);
        }
        progress(installer.permille());
    }
}
