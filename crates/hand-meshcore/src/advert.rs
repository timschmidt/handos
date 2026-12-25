//! What a node tells about itself: kind, name, and position if it wants to.

use crate::model::{Kind, Name, Position};
use crate::text::fit;

pub(crate) const MAX_DATA: usize = 32;

const POSITION: u8 = 0x10;
const EXTRA_1: u8 = 0x20;
const EXTRA_2: u8 = 0x40;
const NAME: u8 = 0x80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct About {
    pub kind: Kind,
    pub name: Name,
    pub position: Option<Position>,
}

fn number(data: &mut &[u8]) -> Option<i32> {
    let (bytes, rest) = data.split_first_chunk()?;
    *data = rest;
    Some(i32::from_le_bytes(*bytes))
}

impl About {
    pub fn parse(data: &[u8]) -> Option<Self> {
        let (&flags, mut rest) = data.split_first()?;
        let position = if flags & POSITION != 0 { Position::new(number(&mut rest)?, number(&mut rest)?) } else { None };
        for extra in [EXTRA_1, EXTRA_2] {
            if flags & extra != 0 {
                rest = rest.get(2..)?;
            }
        }
        let name = if flags & NAME != 0 { Name::from_bytes(rest) } else { Name::default() };
        let kind = match flags & 15 {
            1 => Kind::Person,
            2 => Kind::Repeater,
            3 => Kind::Room,
            4 => Kind::Sensor,
            _ => Kind::Unknown,
        };
        Some(Self { kind, name, position })
    }

    /// Always a companion's. The name is cut if there is no room for it.
    pub fn write(name: &str, position: Option<Position>, out: &mut [u8; MAX_DATA]) -> usize {
        out[0] = 1;
        let mut len = 1;
        if let Some(p) = position {
            out[0] |= POSITION;
            out[1..5].copy_from_slice(&p.latitude().to_le_bytes());
            out[5..9].copy_from_slice(&p.longitude().to_le_bytes());
            len = 9;
        }
        let name = fit(name, MAX_DATA - len);
        if !name.is_empty() {
            out[0] |= NAME;
            out[len..len + name.len()].copy_from_slice(name.as_bytes());
            len += name.len();
        }
        len
    }
}
