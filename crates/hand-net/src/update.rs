//! Firmware from a server that the owner set; there is no default. The file
//! is the one that `cargo xtask sign` makes. What counts are its signatures
//! (`hand-update`), so the server needs no trust and may even be one without
//! encryption nearby.
//!
//! But a server can offer an old file with a good signature, to bring back a
//! fault that was repaired. So [`load`] wants a [`Plan`], which only
//! `hand-update` makes, after it has compared the build with the running one.
//! For an older one it wants to be told what the owner agreed to
//! ([`Offer::plan`]).

use embedded_nal_async::{Dns, TcpConnect};
use embedded_storage_async::nor_flash::{NorFlash, ReadNorFlash};
use hand_update::{Ask, Device, HEADER_LEN, Header, Installer, Plan, Verified};

use crate::Error;
use crate::http::{Client, Get, MAX_TAG};
use crate::tiles::Purpose::Keep;
use crate::url::Text;

/// A signed update that lies on the server.
#[derive(Clone, Debug)]
pub struct Offer {
    header: Header,
    tag: Text<MAX_TAG>,
}

impl Offer {
    /// What it says about itself, to be shown. It does not say whether it may
    /// be installed.
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// Whether it may be installed on `device`, and what of it. With
    /// [`Ask::Newer`] an older build is `Error::Update(Older)`, and one that is
    /// installed already `Error::Update(Nothing)`. `room` as for [`look`].
    pub async fn plan<F: ReadNorFlash>(
        &self,
        device: &Device<'_>,
        flash: &mut F,
        ask: Ask,
        room: &mut [u8],
    ) -> Result<Plan, Error> {
        device.plan(flash, &self.header, Some(self.header.file_len()), ask, room).await.map_err(Error::Update)
    }
}

/// Look for an update for `device` at `url`. Reads only its header and the
/// signatures, into `room`: [`ROOM`](hand_update::ROOM) bytes. They stay there
/// for [`Device::note`], which some plans need.
pub async fn look<'a, T: TcpConnect + 'a, D: Dns>(
    client: &mut Client<'a, T, D>,
    url: &str,
    device: &Device<'_>,
    room: &mut [u8],
) -> Result<Offer, Error> {
    let head = room.get_mut(..HEADER_LEN).ok_or(Error::Update(hand_update::Error::Setup))?;
    let mut reply = client.get(&Get::new(url, Keep).range(0, Some(HEADER_LEN as u64))).await?;
    let n = reply.read_all(head).await?.len();
    let header = Header::open(&head[..n], device.keys, device.board).map_err(Error::Update)?;
    // Wrong here is wrong for every device, so say it before the download.
    if reply.answer.total.is_some_and(|t| t != header.file_len()) {
        return Err(Error::Damaged);
    }
    Ok(Offer { header, tag: reply.answer.tag })
}

/// Load the part of the file that is next in `plan` with `installer`, which
/// [`Device::installer`] made for the same plan, and read it back. The plan is
/// from [`Offer::plan`], or from [`Device::waiting`] for a Rune image that is
/// still to come; then look for the file again first. After an error for which
/// [`Error::passes`] says yes, call again with the same installer: it goes on
/// where it was. `progress` hears of every step ([`Installer::permille`]).
///
/// The result is what [`Device::finish`] asks for.
pub async fn load<'a, T: TcpConnect + 'a, D: Dns, F: NorFlash>(
    client: &mut Client<'a, T, D>,
    url: &str,
    offer: &Offer,
    plan: &Plan,
    installer: &mut Installer<'_>,
    flash: &mut F,
    mut progress: impl FnMut(u16),
) -> Result<Verified, Error> {
    // An installer can also be made without a plan, for the workshop.
    let header = plan.header();
    if *header != offer.header || *header != *installer.header() || plan.next() != installer.kind() {
        return Err(Error::Changed);
    }
    let len = header.image_len;
    if installer.received() < len {
        let from = HEADER_LEN as u64 + u64::from(installer.received());
        // Only this part: the next one has its own time.
        let kind = installer.kind();
        let end = header.start(kind).saturating_add(header.part(kind).map_or(0, |p| p.len));
        let left = u64::from(end.saturating_sub(installer.received()));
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
