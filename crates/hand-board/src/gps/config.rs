//! Settings of the receiver, sent as UBX-CFG-VALSET. Keys and values: M10 interface 4.9.
use super::ubx::frame;

pub(super) const VALSET: (u8, u8) = (0x06, 0x8A);
/// Only to the RAM of the receiver. What is written to its backup memory would stay for days, also for other firmware.
const LAYER_RAM: u8 = 1;

/// How the receiver spends its current while it is on.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Tracking {
    /// 13 mA with the default systems (MIA DS table 16, VCC and V_IO).
    #[default]
    Continuous,
    /// It listens in pieces once it has a good fix: 8 mA, and somewhat less exact. New orbits are fetched in between.
    Cyclic,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Settings {
    pub tracking: Tracking,
    /// Report the satellites every that many seconds; 0 for never. For the page that shows them.
    pub satellites_every: u8,
}

/// The longest settings frame: 8 bytes of frame, 4 of header, 10 keys of 5 bytes.
pub(super) const FRAME: usize = 8 + 4 + ENTRIES * 5;
const ENTRIES: usize = 10;

impl Settings {
    pub(super) fn frame<'b>(&self, buffer: &'b mut [u8; FRAME]) -> &'b [u8] {
        // Numbers of the keys for UART1. All of them are one byte or one bit, which is sent as a byte.
        let entries: [(u32, u8); ENTRIES] = [
            // Out: UBX yes, NMEA no.
            (0x1074_0001, 1),
            (0x1074_0002, 0),
            // In: nothing but UBX.
            (0x1073_0001, 1),
            (0x1073_0002, 0),
            // NAV-PVT with every fix, NAV-SAT now and then.
            (0x2091_0007, 1),
            (0x2091_0016, self.satellites_every),
            // Movement as of something carried: "portable", the default, made certain.
            (0x2011_0021, 0),
            // Answer to assistance messages.
            (0x1011_0025, 1),
            // Keep looking when there is no signal. Otherwise it would switch itself off and on, which needs the clock
            // crystal that this board does not have.
            (0x10D0_0008, 1),
            // The power-save mode last, as the manual asks (3.6.2.6): 0 is off, 2 cyclic. 1, on/off, needs the crystal.
            (0x20D0_0001, if self.tracking == Tracking::Cyclic { 2 } else { 0 }),
        ];
        let mut payload = [0; 4 + ENTRIES * 5];
        payload[1] = LAYER_RAM;
        for (place, (key, value)) in payload[4..].as_chunks_mut::<5>().0.iter_mut().zip(entries) {
            place[..4].copy_from_slice(&key.to_le_bytes());
            place[4] = value;
        }
        frame(VALSET.0, VALSET.1, &payload, buffer).unwrap_or_default()
    }
}

/// Lets the receiver reckon the orbits that it has heard some three days ahead, and use them at its next starts
/// ("AssistNow Autonomous", integration manual 2.12.4: off by default). It needs no service, and keeps them in its own
/// memory. A frame of its own, so that a receiver that refuses it takes the other settings all the same.
pub fn orbits_ahead(buffer: &mut [u8; 17]) -> &[u8] {
    let mut payload = [0; 4 + 5];
    payload[1] = LAYER_RAM;
    // CFG-ANA-USE_ANA (M10 interface 4.9.1).
    payload[4..8].copy_from_slice(&0x1023_0001_u32.to_le_bytes());
    payload[8] = 1;
    frame(VALSET.0, VALSET.1, &payload, buffer).unwrap_or_default()
}

/// UBX-RXM-PMREQ (M10 interface 3.16.6): standby without an end, until something moves on the UART.
pub(super) fn standby(buffer: &mut [u8; 24]) -> &[u8] {
    let mut payload = [0; 16];
    // Backup mode, "force".
    payload[8] = 0b110;
    payload[12] = 1 << 3;
    frame(0x02, 0x41, &payload, buffer).unwrap_or_default()
}
