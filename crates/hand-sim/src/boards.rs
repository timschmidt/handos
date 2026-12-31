//! Bluetooth keyboards that are none: what the radio of the device would tell
//! about three of them, and keys that a script or the window presses there.
//!
//! | Name | What it is for |
//! |---|---|
//! | Keys One | pairs with the number [`PASSKEY`], which has to be typed on it |
//! | Pocket Keys | cannot take a number |
//! | Old Board | cannot do LE Secure Connections |

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as Raw;
use hand_blue::line::{Bonds, FOUND, Found, News, Order, Trouble};
use hand_blue::{Address, Bond};
use hand_hid::Change;
use hand_system::keyboards::{Line, Stroke};
use std::collections::VecDeque;

/// On the device it is another one each time.
pub const PASSKEY: u32 = 402_718;
/// So long somebody has to type it, in milliseconds.
const PATIENCE: u64 = 30_000;
/// So long the radio looks around, and until a paired one is there.
const LOOKS: u64 = 5_000;
const COMES: u64 = 600;

const AROUND: [(&str, i8); 3] = [("Keys One", -52), ("Pocket Keys", -70), ("Old Board", -84)];

fn found(i: usize) -> Found {
    let (name, signal) = AROUND[i];
    Found { address: Address { bytes: [i as u8 + 1, 0, 0, 0, 0, 0xc0], random: true }, name: name.into(), signal }
}

fn bond(f: &Found, checked: bool) -> Bond {
    let mut key = [0; 16];
    crate::machine::random(&mut key);
    Bond { name: f.name, address: f.address, identity: None, key, checked }
}

pub struct Boards {
    pub line: Line<Raw>,
    bonds: Bonds,
    on: bool,
    connected: Option<Address>,
    /// What the radio is going to say, and when.
    plan: VecDeque<(u64, News)>,
    /// The one that is asked to pair, and what was typed on it so far.
    calls: Option<(Found, String)>,
    ms: u64,
}

impl Default for Boards {
    fn default() -> Self {
        Self::new()
    }
}

impl Boards {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            line: Line::new(),
            bonds: [None; _],
            on: false,
            connected: None,
            plan: VecDeque::new(),
            calls: None,
            ms: 0,
        }
    }

    fn say(&mut self, after: u64, news: News) {
        self.plan.push_back((self.ms + after, news));
    }

    /// The keyboard is out of reach now, or its battery is empty. It does not
    /// come back before somebody uses it.
    pub fn go(&mut self) {
        if self.connected.take().is_some() {
            _ = self.line.keys.try_send(Stroke::Release);
            self.say(0, News::Lost);
        }
    }

    /// A paired one was used, and looks for us.
    pub fn come(&mut self) {
        if self.on
            && self.connected.is_none()
            && self.calls.is_none()
            && let Some(b) = self.bonds.iter().flatten().next().copied()
        {
            self.connected = Some(b.address);
            self.say(COMES, News::Back(b.address));
        }
    }

    /// A key of it, by its number in the usage tables of USB. False if nobody
    /// hears it.
    pub fn key(&mut self, key: u8, down: bool) -> bool {
        if self.connected.is_some() {
            return self.line.keys.try_send(Stroke::Key(Change { key, down })).is_ok();
        }
        let Some((f, typed)) = &mut self.calls else { return false };
        match key {
            _ if !down => {}
            0x1e..=0x27 => typed.push(char::from(b'0' + (key - 0x1d) % 10)),
            0x28 if *typed == format!("{PASSKEY:06}") => {
                let b = bond(f, true);
                self.paired(b);
            }
            0x28 => self.fails(Trouble::Passkey),
            _ => {}
        }
        true
    }

    fn paired(&mut self, b: Bond) {
        (self.calls, self.connected) = (None, Some(b.address));
        self.plan.clear();
        self.say(200, News::Paired(b));
    }

    fn fails(&mut self, why: Trouble) {
        self.calls = None;
        self.plan.clear();
        self.say(200, News::Failed(why));
    }

    fn order(&mut self, o: Order) {
        match o {
            Order::On { bonds, .. } => {
                (self.on, self.bonds) = (true, bonds);
                self.say(100, News::On);
                self.come();
            }
            Order::Off => {
                self.go();
                (self.on, self.calls) = (false, None);
                self.plan.clear();
                self.say(0, News::Off(true));
            }
            Order::Look => {
                let mut all = [None; FOUND];
                (0..AROUND.len()).for_each(|i| all[i] = Some(found(i)));
                self.say(COMES, News::Seen(all));
                self.say(LOOKS, News::Looked);
            }
            Order::Calm => {
                self.plan.clear();
                self.say(0, News::Looked);
            }
            Order::Pair(f) => {
                // It does not look any more.
                self.plan.clear();
                self.go();
                self.calls = Some((f, String::new()));
                if f.address == found(0).address {
                    self.say(400, News::Passkey(PASSKEY));
                    self.say(PATIENCE, News::Failed(Trouble::Passkey));
                } else if f.address == found(1).address {
                    self.say(400, News::Unchecked);
                } else {
                    self.fails(Trouble::TooOld);
                }
            }
            Order::Answer(yes) => match self.calls.take() {
                Some((f, _)) if yes => self.paired(bond(&f, false)),
                Some(_) => self.fails(Trouble::Refused),
                None => {}
            },
            Order::Cancel => {
                self.calls = None;
                self.plan.clear();
            }
            Order::Bonds(b) => {
                self.bonds = b;
                if !b.iter().flatten().any(|b| Some(b.address) == self.connected) {
                    self.go();
                }
            }
        }
    }

    /// Does what the radio does until `ms`.
    pub fn run(&mut self, ms: u64) {
        self.ms = ms;
        while let Ok(o) = self.line.orders.try_receive() {
            self.order(o);
        }
        while let Some((at, news)) = self.plan.front()
            && *at <= ms
            && self.line.news.try_send(*news).is_ok()
        {
            if matches!(news, News::Failed(_)) {
                self.calls = None;
            }
            self.plan.pop_front();
        }
    }
}

/// The number of a key by its name: a letter, a digit, or one of these.
#[must_use]
pub fn usage(name: &str) -> Option<u8> {
    let named = [
        ("enter", 0x28),
        ("esc", 0x29),
        ("backspace", 0x2a),
        ("tab", 0x2b),
        ("space", 0x2c),
        ("minus", 0x2d),
        ("f1", 0x3a),
        ("f5", 0x3e),
        ("f12", 0x45),
        ("delete", 0x4c),
        ("right", 0x4f),
        ("left", 0x50),
        ("down", 0x51),
        ("up", 0x52),
        ("ctrl", 0xe0),
        ("shift", 0xe1),
        ("alt", 0xe2),
        ("altgr", 0xe6),
    ];
    match name.as_bytes() {
        [c @ b'a'..=b'z'] => Some(c - b'a' + 4),
        [b'0'] => Some(0x27),
        [c @ b'1'..=b'9'] => Some(c - b'1' + 0x1e),
        _ => named.iter().find(|n| n.0 == name).map(|n| n.1),
    }
}
