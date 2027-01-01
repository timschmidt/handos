//! The tunnel as the owner sees it: one, entered by hand or from a `.conf` file
//! of the card, and what they want of it. The task with the sockets is
//! `crate::tunnel`; both meet at the [`Line`](line::Line).
//!
//! - Its keys are sealed by the vault, as the passwords of Wi-Fi: after a start
//!   they can be read once the device was unlocked. Until then a tunnel that is
//!   switched on keeps everything in.
//! - Whether it is switched on is not sealed, since that has to be known before.
//! - A handshake carries the time, and the server takes none that is older than
//!   the last one. A clock that an empty battery has set back must not lock the
//!   owner out, so the end of each stretch of times goes into flash before the
//!   first of them is used: [`Stamps`].

use crate::bare::Rest;
use crate::carry::trouble;
use crate::folder::{Path, below, find};
use crate::joined::Joined;
use crate::keeper::Dice;
use crate::kept::Drawer;
use core::net::Ipv4Addr;
use embassy_sync::blocking_mutex::raw::RawMutex;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::Notice;
use hand_apps::services::{
    Files as _, Trouble, Vpn as Service, VpnFault, VpnFile, VpnForm, VpnFound, VpnSearch, VpnState, VpnWay,
};
use hand_apps::strings::Strings;
use hand_fs::{BlockDevice, OpenMode, Volume};
use hand_ui::{Str, text};
use hand_vault::Random;
use hand_vault::keys::{OVERHEAD, Sealer};
use hand_wg::conf::{Error, KEY_TEXT, LEAST_MTU, MTU, RECORD, is_six, read_ip, read_key, read_net, write_key};
use hand_wg::tunnel::Stamps;
use hand_wg::{Conf, Net};
use zeroize::{Zeroize, Zeroizing};

pub mod line;
mod search;

use line::{Line, Told, Way, Wish};
use search::Search;

/// In the store of the networks, behind them.
const HEAD: u16 = 0x100;
const CONF: u16 = 0x101;
const CONTEXT: &[u8] = b"wireguard";
/// The longest file. The usual one has 300 bytes.
const LONGEST: usize = 8 << 10;
/// The clock has been set forward if it is that much ahead, ms.
const SET: i64 = 2_000;

/// What has to be known before anybody unlocks the device.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Head {
    /// There is a tunnel. Without one the rest stays, for the next.
    there: bool,
    on: bool,
    all: bool,
    /// No handshake has carried a later time, in seconds.
    end: u64,
}

impl Head {
    fn encode(&self) -> [u8; 10] {
        let mut b = [1; 10];
        b[1] = u8::from(self.there) | u8::from(self.on) << 1 | u8::from(self.all) << 2;
        b[2..].copy_from_slice(&self.end.to_le_bytes());
        b
    }

    fn decode(b: &[u8]) -> Option<Self> {
        let (&[1, f], end) = b.split_first_chunk()? else { return None };
        let end = u64::from_le_bytes(end.try_into().ok()?);
        Some(Self { there: f & 1 != 0, on: f & 2 != 0, all: f & 4 != 0, end })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Keys {
    /// Nobody has unlocked the device.
    #[default]
    Sealed,
    Read,
    /// The lock was made anew since, or the record is damaged.
    Lost,
}

/// What the owner asked of the card.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Errand {
    Read,
    Delete,
}

/// See the [module's](self) description.
#[derive(Default)]
pub(crate) struct Vpn {
    head: Head,
    keys: Keys,
    /// What may be shown of the keys.
    shown: VpnState,
    told: Told,
    /// The task has to hear of the owner's wish.
    news: bool,
    /// How far the clock was ahead of the time since the start when the last
    /// stretch began, ms.
    ahead: i64,
    ms: u64,
    failed: bool,
    errand: Option<Errand>,
    /// The file that was opened last: folder, place in it, name.
    place: Option<(Path, u32, Str<64>)>,
    file: VpnFile,
    opened: Option<Conf>,
    pub(crate) search: Search,
}

/// How the file and the page write it.
fn shown(conf: &Conf, all: bool) -> VpnState {
    VpnState {
        all,
        every: conf.is_all(),
        host: conf.host().into(),
        port: conf.port,
        address: text!("{}", Ipv4Addr::from(conf.address.ip)),
        shared: conf.shared != [0; 32],
        ..VpnState::default()
    }
}

fn key_text(key: &[u8; 32]) -> Str<44> {
    core::str::from_utf8(&write_key(key)).unwrap_or("").into()
}

/// "10.0.0.0/8, 192.0.2.1/32". What does not fit is left out.
fn nets_text(conf: &Conf) -> Str<128> {
    let mut out = Str::new();
    if conf.is_all() && conf.nets().count() == 1 {
        return out;
    }
    for n in conf.nets() {
        let next: Str<24> = text!("{}{}/{}", if out.is_empty() { "" } else { ", " }, Ipv4Addr::from(n.ip), n.bits);
        if out.len() + next.len() > 128 {
            break;
        }
        out.push_str(&next);
    }
    out
}

fn form(conf: &Conf) -> VpnForm {
    let mut dns: Str<64> = Str::new();
    for d in conf.dns.iter().filter(|d| **d != [0; 4]) {
        dns.push_str(if dns.is_empty() { "" } else { ", " });
        dns.push_str(&text!("{}", Ipv4Addr::from(*d)) as &Str<16>);
    }
    let number = |n: u16, usual: u16| if n == usual { Str::new() } else { text!("{n}") };
    VpnForm {
        host: conf.host().into(),
        port: number(conf.port, USUAL_PORT),
        peer: key_text(&conf.peer).as_str().into(),
        shared: Str::new(),
        own: Str::new(),
        address: text!("{}/{}", Ipv4Addr::from(conf.address.ip), conf.address.bits),
        dns,
        nets: nets_text(conf),
        keep: number(conf.keepalive, 0),
        mtu: number(conf.mtu, MTU),
    }
}

const USUAL_PORT: u16 = 51820;

/// The parts of a list.
fn parts(list: &str) -> impl Iterator<Item = &str> {
    list.split([',', ' ']).filter(|p| !p.is_empty())
}

/// A key that somebody has typed: also without the sign at its end, which says
/// nothing and is not on the keyboard.
fn typed_key(text: &str) -> Option<Zeroizing<[u8; 32]>> {
    let mut whole: Str<48> = text.trim().into();
    if whole.len() == KEY_TEXT - 1 {
        whole.push_str("=");
    }
    let key = read_key(&whole);
    whole.clear();
    key
}

/// Puts into `conf` what was entered.
fn enter(conf: &mut Conf, f: &VpnForm) -> Result<(), VpnFault> {
    // The server's owner may have listed IPv6 as well. There is none here, so it
    // is left out, as in a file.
    let four = |text| parts(text).filter(|p| !is_six(p));
    if !f.own.trim().is_empty() {
        conf.private = *typed_key(&f.own).ok_or(VpnFault::Own)?;
    }
    conf.address = four(&f.address).next().and_then(read_net).filter(|n| n.ip != [0; 4]).ok_or(VpnFault::Address)?;
    let mut dns = [[0; 4]; 2];
    for (i, d) in four(&f.dns).enumerate() {
        *dns.get_mut(i).ok_or(VpnFault::Dns)? = read_ip(d).ok_or(VpnFault::Dns)?;
    }
    conf.dns = dns;
    conf.mtu = if f.mtu.is_empty() { MTU } else { f.mtu.parse().unwrap_or(0) };
    if !(LEAST_MTU..=MTU).contains(&conf.mtu) {
        return Err(VpnFault::Mtu);
    }
    conf.peer = *typed_key(&f.peer).ok_or(VpnFault::Peer)?;
    if !f.shared.trim().is_empty() {
        conf.shared = *typed_key(&f.shared).ok_or(VpnFault::Shared)?;
    }
    // The list may have been longer than what was shown of it.
    if f.nets != nets_text(conf) || conf.nets().next().is_none() {
        conf.allowed = Conf::default().allowed;
        for n in four(&f.nets) {
            if !read_net(n).is_some_and(|n| conf.add_net(n)) {
                return Err(VpnFault::Nets);
            }
        }
        if conf.nets().next().is_none() {
            if parts(&f.nets).next().is_some() {
                return Err(VpnFault::Nets);
            }
            conf.add_net(Net::ALL);
        }
    }
    conf.port = if f.port.is_empty() { USUAL_PORT } else { f.port.parse().unwrap_or(0) };
    if !conf.set_host(f.host.trim()) || conf.port == 0 {
        return Err(VpnFault::Host);
    }
    conf.keepalive = f.keep.parse().unwrap_or(0);
    Ok(())
}

fn why(e: Error, s: &Strings) -> Str<96> {
    let (i, line) = match e {
        Error::Line(n) => (0, n),
        Error::Peers(n) => (1, n),
        Error::Six(n) => (2, n),
        Error::TooMany(n) => (3, n),
        Error::NoPrivateKey => (4, 0),
        Error::NoPublicKey => (5, 0),
        Error::NoAddress => (6, 0),
        Error::NoEndpoint => (7, 0),
        Error::NoNets => (8, 0),
    };
    let what = s.vpn_refused[i];
    if line == 0 { what.into() } else { text!("{} {line} {what}", s.vpn_line) }
}

impl Vpn {
    /// Reads what is kept. Once, at the start.
    pub(crate) fn open<F: NorFlash>(&mut self, store: Option<&mut Drawer<F>>) {
        self.news = true;
        let Some(store) = store else { return };
        let mut buf = [0; 512];
        self.head = match store.get(HEAD, &mut buf).and_then(Head::decode) {
            Some(h) => h,
            // Nobody knows any more what the owner wanted: rather nothing.
            None if store.get(CONF, &mut buf).is_some() => Head { there: true, on: true, all: true, end: 0 },
            None => Head::default(),
        };
        if !self.head.there && store.get(CONF, &mut buf).is_some() {
            // The power went while it was being deleted, or before a new one was there.
            self.failed |= store.remove(CONF).is_err();
        }
    }

    fn keep_head<F: NorFlash>(&mut self, store: Option<&mut Drawer<F>>) {
        let done = store.map(|s| s.put(HEAD, &self.head.encode()));
        self.failed |= !matches!(done, Some(Ok(_)));
    }

    /// True once if something could not be written down.
    pub(crate) fn not_kept(&mut self) -> bool {
        core::mem::take(&mut self.failed)
    }

    fn load<F: NorFlash>(store: Option<&mut Drawer<F>>, sealer: &Sealer<'_>) -> Option<Conf> {
        let mut buf = Zeroizing::new([0; 512]);
        let n = store?.get(CONF, &mut *buf)?.len();
        Conf::from_record(sealer.open(&[CONTEXT], &mut buf[..n]).ok()?).filter(|c| c.check().is_ok())
    }

    fn store<F: NorFlash>(
        &mut self,
        conf: &Conf,
        store: Option<&mut Drawer<F>>,
        (sealer, mut dice): (Option<Sealer<'_>>, Dice),
    ) -> Result<(), VpnFault> {
        let sealer = sealer.ok_or(VpnFault::Locked)?;
        let (mut plain, mut sealed) = (Zeroizing::new([0; RECORD]), [0; RECORD + OVERHEAD]);
        let n = conf.write(&mut plain);
        let sealed = sealer.seal(&[CONTEXT], &plain[..n], &mut sealed, &mut dice).map_err(|_| VpnFault::NotKept)?;
        let store = store.ok_or(VpnFault::NotKept)?;
        store.put(CONF, sealed).map_err(|_| VpnFault::NotKept)?;
        self.know(conf);
        (self.head.there, self.news) = (true, true);
        self.keep_head(Some(store));
        Ok(())
    }

    fn know(&mut self, conf: &Conf) {
        self.keys = Keys::Read;
        self.shown = VpnState { key: key_text(&conf.public()), ..shown(conf, false) };
    }

    /// Whether nothing may leave beside it.
    fn is_alone(&self) -> bool {
        self.head.on && (self.head.all || self.shown.every || self.keys != Keys::Read)
    }

    fn way(&self) -> VpnWay {
        match (self.keys, self.told.way) {
            _ if !self.head.on => VpnWay::Off,
            (Keys::Sealed, _) => VpnWay::Locked,
            (Keys::Lost, _) => VpnWay::Broken,
            // The task has not come to it yet.
            (_, Way::Off | Way::Trying) => VpnWay::Trying,
            (_, Way::Offline) => VpnWay::Offline,
            (_, Way::NoName) => VpnWay::NoName,
            (_, Way::Up) => VpnWay::Up,
            (_, Way::Silent) => VpnWay::Silent,
        }
    }

    /// It is the tunnel that keeps everybody from the network.
    pub(crate) fn blocks(&self) -> bool {
        self.is_alone() && !matches!(self.way(), VpnWay::Up | VpnWay::Offline)
    }

    /// It is switched on, there is a Wi-Fi, and it does not work.
    pub(crate) fn is_down(&self) -> bool {
        !matches!(self.way(), VpnWay::Off | VpnWay::Up | VpnWay::Offline)
    }

    /// Tells the task what the owner wants, and hears how it is. `utc` is in
    /// seconds, and may be wrong. True if the screen may show something else.
    pub(crate) fn exchange<F: NorFlash, M: RawMutex>(
        &mut self,
        line: &Line<M>,
        mut store: Option<&mut Drawer<F>>,
        sealer: Option<&Sealer<'_>>,
        (ms, utc): (u64, i64),
    ) -> bool {
        self.ms = ms;
        let told = line.told();
        let mut changed = core::mem::replace(&mut self.told, told).way != told.way;
        let mut conf = None;
        if let (true, Keys::Sealed, Some(sealer)) = (self.head.there, self.keys, sealer) {
            conf = Self::load(store.as_deref_mut(), sealer);
            match &conf {
                Some(c) => self.know(c),
                None => self.keys = Keys::Lost,
            }
            (self.news, changed) = (true, true);
        }
        // The server may know a later time than the ones that it got, for
        // example from another device with the same keys, or from before this
        // one was erased. Once the clock is right again it is tried with that.
        let ahead = utc.saturating_mul(1000).saturating_sub_unsigned(ms);
        let set = ahead.saturating_sub(self.ahead) > SET && utc.cast_unsigned() > self.head.end;
        if told.spent || (told.way == Way::Silent && set) {
            self.news = true;
        }
        if core::mem::take(&mut self.news) {
            line.wish(match self.keys {
                _ if !(self.head.there && self.head.on) => Wish::Off,
                Keys::Sealed | Keys::Lost => Wish::Shut,
                Keys::Read => {
                    let conf = conf.or_else(|| Self::load(store.as_deref_mut(), sealer?));
                    let stamps = Stamps::new(utc.max(0).cast_unsigned(), self.head.end);
                    (self.head.end, self.ahead) = (stamps.end(), ahead);
                    self.keep_head(store);
                    conf.map_or(Wish::Shut, |conf| Wish::On { conf, all: self.head.all, stamps })
                }
            });
            self.told = line.told();
            changed = true;
        }
        changed
    }

    fn state(&self) -> Option<VpnState> {
        let t = &self.told;
        self.head.there.then(|| VpnState {
            on: self.head.on,
            all: self.head.all,
            way: self.way(),
            agreed: t.agreed.map(|at| (self.ms.saturating_sub(at) / 60_000) as u32),
            came: t.bytes.0,
            went: t.bytes.1,
            ..self.shown
        })
    }

    fn read(&mut self, folder: Path, index: u32, name: Str<64>) {
        (self.place, self.errand) = (Some((folder, index, name)), Some(Errand::Read));
        (self.file, self.opened) = (VpnFile::Reading, None);
    }

    /// There is another card, or none.
    pub(crate) fn set_card(&mut self, there: bool, words: &'static Strings) {
        self.place = None;
        self.search.set_card(there);
        if self.errand.take() == Some(Errand::Read) {
            self.file = VpnFile::Refused(words.card_troubles[Trouble::Gone as usize].into());
        }
    }
}

impl<F: NorFlash, R: Rest> Joined<'_, F, R> {
    /// Carries what the owner wants to `tunnel::run`, and how it is back. Call
    /// it after each event, also while locked, and whenever
    /// [`Line::news`] says so. True if the screen may show something else now.
    pub fn exchange_vpn<M: RawMutex>(&mut self, line: &Line<M>) -> bool {
        let time = (self.ms, self.organiser.utc().into());
        self.vpn.exchange(line, self.nets.drawer(), self.keeper.wifi().0.as_ref(), time)
    }

    /// What the owner has asked of the card for a tunnel. True if it was
    /// something.
    pub(crate) async fn vpn_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let Some(errand) = self.vpn.errand.take() else { return false };
        let Some((folder, index, name)) = self.vpn.place else { return true };
        let s = self.words;
        match errand {
            Errand::Read => {
                self.vpn.file = match self.read_conf(card, &folder, index, &name).await {
                    Ok(conf) => {
                        let file = VpnFile::Ready(shown(&conf, false));
                        self.vpn.opened = Some(conf);
                        file
                    }
                    Err(why) => VpnFile::Refused(why),
                };
            }
            Errand::Delete => {
                self.vpn.place = None;
                let e = self.folder.scratch();
                let done = async {
                    find(card, &folder, index, &name, e).await?;
                    let path = below(&folder, e.name()).ok_or(hand_fs::Error::NotFound)?;
                    // Whoever deletes only the entry leaves the keys on the card.
                    let mut file = card.open(&path, OpenMode::ReadWrite).await?;
                    let mut rest = file.size();
                    while rest > 0 {
                        let n = card.write(&mut file, &[0; 256][..rest.min(256) as usize]).await?;
                        rest = rest.saturating_sub(n.max(1) as u64);
                    }
                    card.close(file).await?;
                    card.remove(&path).await
                };
                let done = done.await.map_err(|e| s.card_troubles[trouble(&e) as usize]);
                self.care.tell(done.map_or_else(Notice::Refused, |()| Notice::Told(s.vpn_deleted)));
                self.folder.look_again();
            }
        }
        true
    }

    async fn read_conf<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        folder: &str,
        index: u32,
        name: &str,
    ) -> Result<Conf, Str<96>> {
        let s = self.words;
        // The buffer in which programs leave their state.
        if !self.borrow_buffer() {
            return Err(s.no_room_for_it.into());
        }
        let to = self.rune.scratch();
        let to = to.get_mut(..LONGEST).ok_or(s.no_room_for_it)?;
        let e = self.folder.scratch();
        let read = async {
            find(card, folder, index, name, e).await?;
            let mut file = card.open_entry(e)?;
            card.read_exact_or_eof(&mut file, to).await
        };
        let read = read.await.map_err(|e| s.card_troubles[trouble(&e) as usize]);
        let conf = match read {
            Ok(n) if e.size() > n as u64 => Err(s.vpn_too_long.into()),
            Ok(n) => match core::str::from_utf8(&to[..n]) {
                Ok(text) => Conf::read(text).map_err(|e| why(e, s)),
                Err(_) => Err(s.vpn_refused[4].into()),
            },
            Err(e) => Err(e.into()),
        };
        to.zeroize();
        conf
    }
}

impl<F: NorFlash, R: Rest> Service for Joined<'_, F, R> {
    fn vpn(&self) -> Option<VpnState> {
        self.vpn.state()
    }

    fn set_vpn(&mut self, on: bool, all: bool) {
        let v = &mut self.vpn;
        if v.head.there && (v.head.on, v.head.all) != (on, all) {
            (v.head.on, v.head.all, v.news) = (on, all, true);
            v.keep_head(self.nets.drawer());
        }
    }

    fn vpn_form(&mut self) -> VpnForm {
        let conf = self.keeper.wifi().0.and_then(|s| Vpn::load(self.nets.drawer(), &s));
        conf.map_or_else(VpnForm::default, |c| form(&c))
    }

    fn save_vpn(&mut self, f: &VpnForm) -> Result<(), VpnFault> {
        let (sealer, mut dice) = self.keeper.wifi();
        let old = Vpn::load(self.nets.drawer(), sealer.as_ref().ok_or(VpnFault::Locked)?);
        let new = !self.vpn.head.there;
        let mut conf = old.unwrap_or_default();
        enter(&mut conf, f)?;
        if conf.private == [0; 32] {
            dice.fill(&mut conf.private).map_err(|_| VpnFault::NotKept)?;
        }
        self.vpn.store(&conf, self.nets.drawer(), (sealer, dice))?;
        if new {
            // The server has to know our key first. It does if it came from there.
            self.vpn.head.on = !f.own.trim().is_empty();
            self.vpn.keep_head(self.nets.drawer());
        }
        Ok(())
    }

    fn forget_vpn(&mut self) {
        let v = &mut self.vpn;
        let mut store = self.nets.drawer();
        // The time stays: the server still knows it if the same keys come back.
        v.head = Head { end: v.head.end, ..Head::default() };
        (v.keys, v.shown, v.news) = (Keys::Sealed, VpnState::default(), true);
        // First: a tunnel without its keys would let nothing through, and `open` deletes keys without a tunnel.
        v.keep_head(store.as_deref_mut());
        v.failed |= store.is_some_and(|s| s.remove(CONF).is_err());
    }

    fn open_vpn_file(&mut self, i: usize) -> bool {
        let Some(row) = self.folder.file(i).filter(|r| !r.folder) else { return false };
        let Some((folder, index)) = self.folder.place(i) else { return false };
        self.vpn.read(folder.into(), index, row.name);
        true
    }

    fn look_for_vpns(&mut self) {
        self.vpn.search = Search::new(self.folder.has_card());
    }

    fn vpn_search(&self) -> VpnSearch {
        self.vpn.search.state
    }

    fn vpn_found(&self, i: usize) -> Option<VpnFound> {
        self.vpn.search.get(i).map(|f| f.0)
    }

    fn open_vpn_found(&mut self, i: usize) -> bool {
        let Some((found, index)) = self.vpn.search.get(i) else { return false };
        let Some(folder) = search::path(&found.folder) else { return false };
        self.vpn.read(folder, index, found.name);
        true
    }

    fn vpn_file(&self) -> VpnFile {
        self.vpn.file
    }

    fn take_vpn_file(&mut self) -> Result<(), VpnFault> {
        let conf = self.vpn.opened.take().ok_or(VpnFault::NotKept)?;
        let done = self.vpn.store(&conf, self.nets.drawer(), self.keeper.wifi());
        if done.is_ok() {
            (self.vpn.head.on, self.vpn.head.all) = (true, conf.is_all());
            self.vpn.keep_head(self.nets.drawer());
        } else {
            self.vpn.opened = Some(conf);
        }
        done
    }

    fn close_vpn_file(&mut self, delete: bool) {
        let v = &mut self.vpn;
        (v.file, v.opened) = (VpnFile::Nothing, None);
        if delete {
            v.errand = Some(Errand::Delete);
        } else if v.errand != Some(Errand::Delete) {
            (v.errand, v.place) = (None, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hand_sim::flash::Flash;

    const KEY: &str = "YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmI=";

    fn drawer() -> Drawer<Flash> {
        Drawer::mount(Flash::new(crate::kept::SIZE)).unwrap()
    }

    #[test]
    fn the_head_reads_back_and_noise_does_not() {
        for i in 0..8 {
            let head = Head { there: i & 1 != 0, on: i & 2 != 0, all: i & 4 != 0, end: u64::MAX / 3 };
            assert_eq!(Head::decode(&head.encode()), Some(head));
        }
        assert_eq!(Head::decode(&[]), None);
        assert_eq!(Head::decode(&[2; 10]), None);
        assert_eq!(Head::decode(&[1; 11]), None);
    }

    /// What the owner wanted cannot be read any more, but there was a tunnel.
    #[test]
    fn without_its_head_a_tunnel_keeps_everything_in() {
        let mut store = drawer();
        let mut v = Vpn::default();
        v.open(Some(&mut store));
        assert_eq!((v.head, v.is_alone()), (Head::default(), false));
        store.put(CONF, &[7; 99]).unwrap();
        let mut v = Vpn::default();
        v.open(Some(&mut store));
        assert!(v.head.there && v.is_alone() && v.blocks());
        let line = Line::<embassy_sync::blocking_mutex::raw::NoopRawMutex>::new();
        v.exchange(&line, Some(&mut store), None, (1, 1));
        assert!(line.is_shut());
        assert_eq!(v.way(), VpnWay::Locked);
    }

    /// The power went between the two writes of deleting it.
    #[test]
    fn keys_without_a_tunnel_are_deleted() {
        let mut store = drawer();
        store.put(CONF, &[7; 99]).unwrap();
        store.put(HEAD, &Head { end: 5, ..Head::default() }.encode()).unwrap();
        let mut v = Vpn::default();
        v.open(Some(&mut store));
        assert!(!v.head.there && v.head.end == 5 && !v.is_alone());
        assert_eq!(store.get(CONF, &mut [0; 512]), None);
    }

    /// Nothing is said to the task about a tunnel that nobody has made.
    #[test]
    fn without_a_tunnel_the_line_is_opened() {
        let line = Line::<embassy_sync::blocking_mutex::raw::NoopRawMutex>::new();
        assert!(line.is_shut());
        let mut v = Vpn::default();
        v.open(Some(&mut drawer()));
        v.exchange(&line, Some(&mut drawer()), None, (1, 1));
        assert!(!line.is_shut());
        assert_eq!(v.state(), None);
    }

    fn filled() -> VpnForm {
        VpnForm {
            host: "vpn.example.org".into(),
            peer: KEY.into(),
            address: "10.0.0.2/24".into(),
            ..VpnForm::default()
        }
    }

    #[test]
    fn a_form_comes_back_as_it_was_entered() {
        let mut conf = Conf::default();
        enter(&mut conf, &filled()).unwrap();
        assert!(conf.is_all());
        assert_eq!((conf.port, conf.keepalive, form(&conf)), (USUAL_PORT, 0, filled()));
        let more = VpnForm {
            port: "443".into(),
            dns: "10.0.0.1, 10.0.0.3".into(),
            nets: "10.0.0.0/24, 192.168.7.0/24".into(),
            keep: "25".into(),
            ..filled()
        };
        enter(&mut conf, &more).unwrap();
        assert!(!conf.is_all());
        assert_eq!(form(&conf), more);
        // The shared key is never told, and stays if nothing is entered.
        enter(&mut conf, &VpnForm { shared: KEY.into(), ..more }).unwrap();
        assert_eq!((conf.shared, form(&conf)), ([0x62; 32], more));
        enter(&mut conf, &more).unwrap();
        assert_eq!(conf.shared, [0x62; 32]);
        // Nor is our own.
        enter(&mut conf, &VpnForm { own: KEY.into(), mtu: "1380".into(), ..filled() }).unwrap();
        assert_eq!((conf.private, conf.mtu), ([0x62; 32], 1380));
        assert_eq!(form(&conf), VpnForm { mtu: "1380".into(), ..filled() });
        enter(&mut conf, &filled()).unwrap();
        assert_eq!((conf.private, conf.mtu), ([0x62; 32], MTU));
        // The sign at the end of a key may be missing.
        enter(&mut conf, &VpnForm { peer: KEY[..43].into(), ..filled() }).unwrap();
        assert_eq!(form(&conf), filled());
    }

    /// The page of OpenWrt offers both kinds of addresses.
    #[test]
    fn ipv6_in_a_form_is_left_out() {
        let mut conf = Conf::default();
        let f = VpnForm {
            address: "fd00::2/128, 10.0.0.2/32".into(),
            dns: "192.168.1.1, fd00::1".into(),
            nets: "0.0.0.0/0, ::/0".into(),
            ..filled()
        };
        enter(&mut conf, &f).unwrap();
        assert!(conf.is_all());
        let less = VpnForm { address: "10.0.0.2/32".into(), dns: "192.168.1.1".into(), ..filled() };
        assert_eq!(form(&conf), less);
        for (f, fault) in [
            (VpnForm { nets: "::/0".into(), ..filled() }, VpnFault::Nets),
            (VpnForm { address: "fd00::2/128".into(), ..filled() }, VpnFault::Address),
        ] {
            assert_eq!(enter(&mut Conf::default(), &f), Err(fault), "{f:?}");
        }
    }

    #[test]
    fn a_wrong_field_is_named() {
        let f = filled;
        let cases = [
            (VpnForm { host: " ".into(), ..f() }, VpnFault::Host),
            (VpnForm { port: "0".into(), ..f() }, VpnFault::Host),
            (VpnForm { port: "99999".into(), ..f() }, VpnFault::Host),
            (VpnForm { peer: KEY[1..].into(), ..f() }, VpnFault::Peer),
            (VpnForm { shared: "abc".into(), ..f() }, VpnFault::Shared),
            (VpnForm { own: "abc".into(), ..f() }, VpnFault::Own),
            (VpnForm { mtu: "1500".into(), ..f() }, VpnFault::Mtu),
            (VpnForm { address: "".into(), ..f() }, VpnFault::Address),
            (VpnForm { address: "10.0.0.2/33".into(), ..f() }, VpnFault::Address),
            (VpnForm { dns: "10.0.0.1 10.0.0.2 10.0.0.3".into(), ..f() }, VpnFault::Dns),
            (VpnForm { nets: "10.0.0.0/24, home".into(), ..f() }, VpnFault::Nets),
        ];
        for (form, fault) in cases {
            assert_eq!(enter(&mut Conf::default(), &form), Err(fault), "{form:?}");
        }
    }
}
