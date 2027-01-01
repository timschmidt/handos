//! In a browser: what the rest of the crate finds in place of the parts that
//! need sockets. Nobody can make one of these, so nothing here is ever run.

use crate::card::Card;
use crate::flash::Flash;
use crate::machine::{Outside, Real};
use hand_fs::Volume;
use hand_system::map::{Easel, Painter};
use hand_system::sync::Session;
use std::io;

pub mod net {
    pub use super::Fetcher;
}
pub mod ssh {
    pub use super::Carrier;
}
pub mod sync {
    pub use super::Dock;
}
pub mod wifi {
    pub use super::Wifi;
}

const NONE: &str = "a browser gives no sockets";

pub enum Fetcher {}

impl Fetcher {
    pub fn new(_: &[&[u8]]) -> Result<Self, String> {
        Err(NONE.into())
    }
    pub fn leave(&mut self, _: &mut Volume<'static, Card>) {
        match *self {}
    }
    pub fn new_card(&mut self) {
        match *self {}
    }
    pub fn develop(&self, _: &Painter, _: &mut Easel) -> bool {
        match *self {}
    }
    pub fn carry(&mut self, _: &mut Real<impl Outside>, _: Option<&mut Volume<'static, Card>>) -> bool {
        match *self {}
    }
}

pub enum Carrier {}

impl Carrier {
    pub fn new() -> io::Result<Self> {
        Err(io::Error::new(io::ErrorKind::Unsupported, NONE))
    }
    pub fn close(&self) {
        match *self {}
    }
    pub fn hang_up(&self, _: usize) {
        match *self {}
    }
    pub fn carry(&mut self, _: &mut Real<impl Outside>) -> bool {
        match *self {}
    }
}

pub enum Dock {}

impl Dock {
    pub fn new(_: u16, _: Session<'static, Flash>) -> io::Result<Self> {
        Err(io::Error::new(io::ErrorKind::Unsupported, NONE))
    }
    pub fn new_card(&mut self) {
        match *self {}
    }
    pub fn takes_a_file(&self) -> bool {
        match *self {}
    }
    pub fn take_arrived(&mut self) -> bool {
        match *self {}
    }
    pub fn carry(&mut self, _: &mut Option<Volume<'static, Card>>) -> bool {
        match *self {}
    }
}

pub enum Wifi {}

impl Wifi {
    pub fn carry(&mut self, _: &mut Real<impl Outside>) -> bool {
        match *self {}
    }
}
