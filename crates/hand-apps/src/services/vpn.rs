//! The tunnel through which HandOS goes to the network: WireGuard.

use hand_ui::Str;

/// How it is. The numbers are places in `Strings::vpn_ways`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum VpnWay {
    #[default]
    Off,
    /// Its keys can be read once somebody has unlocked the device.
    Locked,
    /// There is no Wi-Fi.
    Offline,
    /// Nobody knows the server's name.
    NoName,
    Trying,
    Up,
    /// The server does not answer.
    Silent,
    /// Its keys cannot be read any more.
    Broken,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct VpnState {
    /// The owner wants it.
    pub on: bool,
    /// Nothing may leave beside it.
    pub all: bool,
    /// It leads to every address, so nothing could.
    pub every: bool,
    pub way: VpnWay,
    /// Empty while its keys cannot be read, as is all that follows.
    pub host: Str<64>,
    pub port: u16,
    pub address: Str<16>,
    /// What the server has to know of us.
    pub key: Str<44>,
    /// There is a shared key.
    pub shared: bool,
    /// Minutes since both sides last agreed on keys.
    pub agreed: Option<u32>,
    /// Bytes since it was switched on.
    pub came: u64,
    pub went: u64,
}

/// What the owner enters. The keys are written as in a `.conf` file.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct VpnForm {
    pub host: Str<64>,
    pub port: Str<5>,
    /// The server's.
    pub peer: Str<48>,
    /// Never told, only taken. Empty: as it was.
    pub shared: Str<48>,
    /// Our own secret one, likewise. Empty, and there was none: made here.
    pub own: Str<48>,
    pub address: Str<64>,
    pub dns: Str<64>,
    /// The networks behind it. Empty: all.
    pub nets: Str<128>,
    pub keep: Str<5>,
    /// Bytes. Empty: the usual.
    pub mtu: Str<5>,
}

/// What is wrong with it. The numbers are places in `Strings::vpn_faults`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VpnFault {
    Locked,
    Host,
    Peer,
    Shared,
    Address,
    Dns,
    Nets,
    /// The flash does not take it.
    NotKept,
    Own,
    Mtu,
}

/// A file from the card that the owner has opened.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum VpnFile {
    #[default]
    Nothing,
    Reading,
    /// And why.
    Refused(Str<96>),
    /// `key` is empty.
    Ready(VpnState),
}

/// How far looking for such files on the card is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum VpnSearch {
    /// There is no card.
    #[default]
    NoCard,
    Looking,
    Done,
    /// There are more than the list has room for.
    Full,
}

/// A `.conf` file on the card.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct VpnFound {
    pub name: Str<64>,
    /// Empty if it is in none.
    pub folder: Str<64>,
}

pub trait Vpn {
    /// `None` as long as the owner has entered none.
    fn vpn(&self) -> Option<VpnState>;
    fn set_vpn(&mut self, on: bool, all: bool);
    fn vpn_form(&mut self) -> VpnForm;
    /// Makes a key of our own if there is none.
    ///
    /// # Errors
    /// Nothing has changed then.
    fn save_vpn(&mut self, f: &VpnForm) -> Result<(), VpnFault>;
    fn forget_vpn(&mut self);
    /// Reads file `i` of the folder shown. False if it is not on the card.
    fn open_vpn_file(&mut self, i: usize) -> bool;
    /// Looks for `.conf` files on the card, also one folder deep.
    fn look_for_vpns(&mut self);
    fn vpn_search(&self) -> VpnSearch;
    fn vpn_found(&self, i: usize) -> Option<VpnFound>;
    /// Reads the one at this place in that list. False if it is not there.
    fn open_vpn_found(&mut self, i: usize) -> bool;
    fn vpn_file(&self) -> VpnFile;
    /// Takes what the file says in place of what there is, and switches it on.
    ///
    /// # Errors
    /// Nothing has changed then.
    fn take_vpn_file(&mut self) -> Result<(), VpnFault>;
    /// Forgets what was read; and deletes the file for good if `delete`.
    fn close_vpn_file(&mut self, delete: bool);
}
