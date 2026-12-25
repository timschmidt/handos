//! Questions to repeaters, rooms and sensors.

/// What to ask. The answer comes as [`Event::Answer`](crate::Event::Answer). Most servers want a login first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Battery, traffic and reception; read the answer with [`Status::parse`].
    Status = 1,
    /// Measurements, in the Cayenne Low Power Payload format.
    Telemetry = 3,
    /// Who has which rights, for administrators: six bytes of the key and one of rights for each.
    AccessList = 5,
}

/// The state of a repeater or room server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub battery_mv: u16,
    pub waiting_packets: u16,
    pub noise_dbm: i16,
    pub last_rssi_dbm: i16,
    pub received: u32,
    pub sent: u32,
    /// Seconds spent sending.
    pub airtime: u32,
    /// Seconds since the start.
    pub uptime: u32,
    pub last_snr_quarter_db: i16,
}

impl Status {
    pub fn parse(answer: &[u8]) -> Option<Self> {
        // Newer versions append fields; these have always been there.
        let answer: &[u8; 48] = answer.first_chunk()?;
        let short = |at: usize| u16::from_le_bytes([answer[at], answer[at + 1]]);
        let long = |at: usize| short(at) as u32 | (short(at + 2) as u32) << 16;
        Some(Self {
            battery_mv: short(0),
            waiting_packets: short(2),
            noise_dbm: short(4) as i16,
            last_rssi_dbm: short(6) as i16,
            received: long(8),
            sent: long(12),
            airtime: long(16),
            uptime: long(20),
            last_snr_quarter_db: short(42) as i16,
        })
    }
}
