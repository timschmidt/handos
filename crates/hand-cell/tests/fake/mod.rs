//! A modem that is none, for tests here and through the screens of the simulator.
//!
//! Written from the manuals and not from the driver, and nothing is shared with it: two that misread the same line in
//! the same way would agree. What no manual says is marked as a guess, as over there.
//!
//! - \[AT\]: SIMCom, A76XX Series AT Command Manual V1.12
//! - \[HD\]: SIMCom, A7682E Hardware Design V1.05
#![allow(dead_code, reason = "each user takes what it needs")]

pub mod air;

use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Debug)]
pub struct Card {
    pub pin: Option<&'static str>,
    pub puk: &'static str,
    pub pin_left: u8,
    pub puk_left: u8,
    /// PINs that were tried, right or wrong.
    pub tried: Vec<String>,
}

impl Card {
    pub fn open() -> Self {
        Self { pin: None, puk: "12345678", pin_left: 3, puk_left: 10, tried: Vec::new() }
    }
    pub fn with_pin(pin: &'static str) -> Self {
        Self { pin: Some(pin), ..Self::open() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Net {
    /// There is none.
    None,
    Home,
    Roaming,
    Denied,
}

/// What goes wrong.
#[derive(Default, Debug)]
pub struct Faults {
    /// It hears nothing and says nothing.
    pub dumb: bool,
    /// Each answer comes so much later.
    pub slow: u64,
    /// The word about a message comes so much later.
    pub slow_network: u64,
    /// One byte of so many is lost on its way to us, 0 for none.
    pub lose: u32,
    /// So many answers to come are cut in the middle by this line.
    pub cut: Option<(u32, &'static str)>,
    /// It starts anew when it hears a command that begins so, and says no answer.
    pub restart_at: Option<&'static str>,
    /// It starts anew when it has given a message to the network, before it can say so.
    pub restart_after_sending: bool,
    /// Says nothing to a command that begins so, once.
    pub ignore: Option<&'static str>,
    /// Answers a command that begins so with this, once.
    pub refuse: Option<(&'static str, &'static str)>,
    /// Nonsense after every answer.
    pub babble: bool,
    /// Messages cannot be deleted.
    pub sticky: bool,
}

#[derive(Clone, Debug)]
pub struct Talk {
    pub number: String,
    /// \[AT\] 7.2.6: 0 active, 2 dialing, 3 alerting, 4 incoming, 5 waiting.
    pub stat: u8,
    pub ours: bool,
    since: u64,
    rang: u64,
}

/// A message that went to the network.
#[derive(Clone, Debug, PartialEq)]
pub struct Sent {
    pub at: u64,
    pub to: String,
    pub text: String,
    pub reference: u8,
    pub report: bool,
    pub part: Option<(u8, u8, u8)>,
}

pub struct Fake {
    now: u64,
    // The pins.
    supply: bool,
    key: Option<u64>,
    reset: Option<u64>,
    /// Running, and since when.
    on: Option<u64>,
    /// The supply went while it ran.
    pub harmed: bool,
    /// How often it was given power, and how often it looked for a network.
    pub starts: u32,
    pub on_air: u32,
    // The world around it.
    pub card: Option<Card>,
    pub net: Net,
    pub operator: &'static str,
    pub signal: u8,
    pub calls: Vec<Talk>,
    pub sent: Vec<Sent>,
    pub tones: String,
    pub muted: bool,
    /// Everything it was told, one command each.
    pub heard: Vec<String>,
    pub faults: Faults,
    /// The places of its store.
    pub places: u16,
    pub store: BTreeMap<u16, (u8, Vec<u8>)>,
    /// What the network could not deliver: it comes again.
    pub waiting: VecDeque<Vec<u8>>,
    /// Refused calls: who heard "busy".
    pub busy: Vec<String>,
    next_reference: u8,
    // Its settings, gone after each start.
    echo: bool,
    full: bool,
    open: bool,
    registered: Option<u64>,
    creg: bool,
    cereg: bool,
    clip: bool,
    cmee: u8,
    pdu_mode: bool,
    indicate: (u8, u8),
    settled: Option<u64>,
    // The UART.
    line: Vec<u8>,
    /// It waits for a message of so many octets.
    prompt: Option<usize>,
    out: VecDeque<(u64, u8)>,
    dice: u32,
}

impl Default for Fake {
    fn default() -> Self {
        Self::new(Some(Card::open()), Net::Home)
    }
}

impl Fake {
    pub fn new(card: Option<Card>, net: Net) -> Self {
        Self {
            now: 0,
            supply: false,
            key: None,
            reset: None,
            on: None,
            harmed: false,
            starts: 0,
            on_air: 0,
            card,
            net,
            operator: "Example Tel",
            signal: 18,
            calls: Vec::new(),
            sent: Vec::new(),
            tones: String::new(),
            muted: false,
            heard: Vec::new(),
            faults: Faults::default(),
            places: 180,
            store: BTreeMap::new(),
            waiting: VecDeque::new(),
            busy: Vec::new(),
            next_reference: 40,
            echo: true,
            full: true,
            open: false,
            registered: None,
            creg: false,
            cereg: false,
            clip: false,
            cmee: 0,
            // Kept over a start, \[AT\] 9.2.3; and somebody may have used it before us.
            pdu_mode: false,
            indicate: (0, 0),
            settled: None,
            line: Vec::new(),
            prompt: None,
            out: VecDeque::new(),
            dice: 0x1234_5678,
        }
    }

    // -- The pins, \[HD\] 3.2 -------------------------------------------------

    pub fn set_supply(&mut self, on: bool) {
        if !on && self.supply && self.on.is_some() {
            self.harmed = true;
            self.stop();
        }
        self.supply = on;
    }

    pub fn set_key(&mut self, pressed: bool) {
        match (pressed, self.key) {
            (true, None) => self.key = Some(self.now),
            (false, Some(since)) => {
                self.key = None;
                let held = self.now - since;
                if self.on.is_none() && self.supply && held >= 50 {
                    self.start();
                } else if self.on.is_some() && held >= 2_500 {
                    self.stop();
                }
            }
            _ => {}
        }
    }

    pub fn set_reset(&mut self, held: bool) {
        assert!(!held || self.key.is_none(), "never both, 3.2.3");
        match (held, self.reset) {
            (true, None) => self.reset = Some(self.now),
            (false, Some(since)) => {
                self.reset = None;
                if self.supply && self.now - since >= 2_000 {
                    self.start();
                }
            }
            _ => {}
        }
    }

    /// Whatever it is about to say is lost.
    pub fn lose_words(&mut self) {
        self.out.clear();
    }

    pub fn has_power(&self) -> bool {
        self.supply
    }

    pub fn is_on(&self) -> bool {
        self.on.is_some()
    }

    fn stop(&mut self) {
        self.on = None;
        self.calls.clear();
        self.out.clear();
        self.line.clear();
        self.prompt = None;
        self.registered = None;
    }

    /// Also by itself, at any moment.
    pub fn start(&mut self) {
        self.stop();
        self.starts += 1;
        self.on = Some(self.now);
        (self.echo, self.full, self.cmee) = (true, true, 0);
        (self.creg, self.cereg, self.clip) = (false, false, false);
        self.open = self.card.as_ref().is_some_and(|c| c.pin.is_none());
        self.settled = self.open.then_some(self.now + 8_000);
        // \[AT\] 3.2.1: the radio is on after every start.
        self.on_air += 1;
        let ready = self.now + 8_000;
        // Guess: what it says when it has started.
        self.say_at(ready, "*ATREADY: 1");
        if self.open {
            self.say_at(ready + 1, "+CPIN: READY");
        }
    }

    // -- Time --------------------------------------------------------------------

    /// When something happens by itself next.
    pub fn next(&self) -> Option<u64> {
        let out = self.out.front().map(|b| b.0);
        let calls = self.calls.iter().filter(|c| c.stat == 4).map(|c| c.rang + 6_000);
        let net = self
            .settled
            .filter(|_| {
                self.on.is_some() && self.registered.is_none() && self.net != Net::None && self.net != Net::Denied
            })
            .map(|t| t + 2_000);
        let dial = self.calls.iter().filter(|c| c.stat == 2).map(|c| c.since + 1_500);
        out.into_iter().chain(calls).chain(net).chain(dial).min()
    }

    pub fn set_time(&mut self, now: u64) {
        self.now = self.now.max(now);
        let Some(since) = self.on else { return };
        if now < since + 8_000 {
            return;
        }
        let ok = matches!(self.net, Net::Home | Net::Roaming) && self.full;
        if self.registered.is_none() && ok && self.settled.is_some_and(|t| now >= t + 2_000) {
            self.registered = Some(now);
            self.registration();
        }
        if self.registered.is_some() && !ok {
            self.registered = None;
            self.registration();
            if !self.calls.is_empty() {
                self.end("NO CARRIER");
            }
        }
        for i in 0..self.calls.len() {
            let c = &mut self.calls[i];
            if c.stat == 2 && now >= c.since + 1_500 {
                c.stat = 3;
            }
            if c.stat == 4 && now >= c.rang + 6_000 {
                c.rang = now;
                self.ring(i);
            }
        }
        while self.registered.is_some()
            && self.store.len() < self.places.into()
            && let Some(m) = self.waiting.pop_front()
        {
            self.keep(m);
        }
    }

    fn registration(&mut self) {
        let s = self.stat();
        if self.creg {
            self.say(&format!("+CREG: {s}"));
        }
        if self.cereg {
            self.say(&format!("+CEREG: {s}"));
        }
    }

    fn stat(&self) -> u8 {
        match (self.registered, self.net) {
            (Some(_), Net::Roaming) => 5,
            (Some(_), _) => 1,
            (None, Net::Denied) => 3,
            (None, _) if self.full => 2,
            _ => 0,
        }
    }

    // -- The world ---------------------------------------------------------------

    /// Somebody calls. An empty number is withheld.
    pub fn call_in(&mut self, number: &str) {
        if self.registered.is_none() {
            return;
        }
        let stat = if self.calls.is_empty() { 4 } else { 5 };
        let (since, rang) = (self.now, self.now);
        self.calls.push(Talk { number: number.into(), stat, ours: false, since, rang });
        if stat == 4 {
            self.ring(self.calls.len() - 1);
        } else {
            self.say(&format!("+CCWA: \"{number}\",{},1", kind(number)));
        }
    }

    fn ring(&mut self, i: usize) {
        self.say("RING");
        if self.clip {
            let n = self.calls[i].number.clone();
            let validity = u8::from(n.is_empty());
            self.say(&format!("+CLIP: \"{n}\",{},,,,{validity}", kind(&n)));
        }
    }

    pub fn they_answer(&mut self) {
        let now = self.now;
        if let Some(c) = self.calls.iter_mut().find(|c| c.ours) {
            (c.stat, c.since) = (0, now);
            self.say("VOICE CALL: BEGIN");
        }
    }

    /// The first call ends, for this reason.
    pub fn end(&mut self, why: &str) {
        if self.calls.is_empty() {
            return;
        }
        let c = self.calls.remove(0);
        if c.stat == 0 {
            self.say("VOICE CALL: END: 000005");
        }
        if !why.is_empty() {
            self.say(why);
        }
    }

    /// A text, in as many messages as the document allows.
    pub fn text_in(&mut self, from: &str, text: &str, at: [u8; 7]) {
        for m in air::deliver(from, text, at, 7) {
            self.message_in(m);
        }
    }

    /// Service centre and message, as octets.
    pub fn message_in(&mut self, m: Vec<u8>) {
        if self.registered.is_none() || self.store.len() >= self.places.into() {
            self.waiting.push_back(m);
        } else {
            self.keep(m);
        }
    }

    fn keep(&mut self, m: Vec<u8>) {
        let i = (1..).find(|i| !self.store.contains_key(i)).unwrap();
        self.store.insert(i, (0, m));
        if self.indicate.0 == 1 {
            self.say(&format!("+CMTI: \"ME\",{i}"));
        }
    }

    /// The network says what became of a message of ours, \[AT\] 9.2.9.
    pub fn report(&mut self, sent: &Sent, status: u8) {
        let m = air::report(sent, status);
        if self.indicate.1 == 1 {
            self.say(&format!("+CDS: {}\r\n{}", m.len() - 1, air::hex(&m)));
        }
    }

    pub fn say(&mut self, line: &str) {
        self.say_at(self.now, line);
    }

    fn say_at(&mut self, at: u64, line: &str) {
        if self.on.is_some() && !self.faults.dumb {
            self.put(at, &format!("\r\n{line}\r\n"));
        }
    }

    // -- The UART ------------------------------------------------------------------

    /// At 115,200 baud a byte takes a twelfth of a ms.
    fn put(&mut self, at: u64, s: &str) {
        // Whatever comes sooner is said sooner, but a line that has begun is ended.
        let mut i = self.out.partition_point(|b| b.0 <= at);
        while i > 0 && i < self.out.len() && self.out[i - 1].1 != b'\n' {
            i += 1;
        }
        let mut later = self.out.split_off(i);
        let at = self.out.back().map_or(at, |b| at.max(b.0));
        for (i, b) in s.bytes().enumerate() {
            self.dice = self.dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if self.faults.lose == 0 || !(self.dice >> 8).is_multiple_of(self.faults.lose) {
                self.out.push_back((at + i as u64 / 12, b));
            }
        }
        let end = self.out.back().map_or(0, |b| b.0);
        later.iter_mut().for_each(|b| b.0 = b.0.max(end));
        self.out.append(&mut later);
    }

    pub fn read(&mut self, buf: &mut [u8]) -> usize {
        let mut n = 0;
        while n < buf.len()
            && let Some(b) = self.out.front().filter(|b| b.0 <= self.now)
        {
            buf[n] = b.1;
            self.out.pop_front();
            n += 1;
        }
        n
    }

    pub fn write(&mut self, bytes: &[u8]) {
        let deaf = self.on.is_none_or(|t| self.now < t + 8_000) || self.faults.dumb;
        for b in bytes.iter().filter(|_| !deaf) {
            if self.on.is_none() {
                return;
            }
            match (*b, self.prompt) {
                (0x1A, Some(len)) => {
                    self.prompt = None;
                    let text = String::from_utf8(core::mem::take(&mut self.line)).unwrap();
                    self.submit(&text, len);
                }
                (0x1B, Some(_)) => {
                    self.prompt = None;
                    self.line.clear();
                    self.answer("OK");
                }
                (b'\r', None) => {
                    let line = String::from_utf8_lossy(&core::mem::take(&mut self.line)).trim().to_string();
                    if self.echo {
                        self.put(self.now, &format!("{line}\r"));
                    }
                    self.command(&line);
                }
                (b, _) => self.line.push(b),
            }
        }
    }

    fn answer(&mut self, s: &str) {
        let at = self.now + 5 + self.faults.slow;
        let mut s = format!("\r\n{s}\r\n");
        if let Some((n, urc)) = &mut self.faults.cut
            && *n > 0
        {
            *n -= 1;
            s.insert_str(s.len() / 2, &format!("\r\n{urc}\r\n"));
        }
        if self.faults.babble {
            s += "\r\n\u{fffd}@\u{0}+C:::,\"\r\n>>>\r\n+CLCC: x,,\"\r\n";
        }
        self.put(at, &s);
    }

    fn error(&mut self, kind: &str, code: u16) {
        match self.cmee {
            0 => self.answer("ERROR"),
            1 => self.answer(&format!("+{kind} ERROR: {code}")),
            _ => self.answer(&format!("+{kind} ERROR: words")),
        }
    }

    fn submit(&mut self, hex: &str, len: usize) {
        let m = air::unhex(hex);
        if m.len() != len + usize::from(m[0]) + 1 {
            return self.error("CMS", 304);
        }
        if self.registered.is_none() {
            return self.error("CMS", 331);
        }
        self.next_reference = self.next_reference.wrapping_add(1);
        let sent = air::submit(&m, self.next_reference, self.now);
        self.sent.push(sent);
        if self.faults.restart_after_sending {
            self.faults.restart_after_sending = false;
            return self.start();
        }
        let at = self.now + self.faults.slow_network;
        self.put(at, &format!("\r\n+CMGS: {}\r\n\r\nOK\r\n", self.next_reference));
    }

    fn command(&mut self, c: &str) {
        self.heard.push(c.into());
        if self.faults.ignore.is_some_and(|i| c.starts_with(i)) {
            self.faults.ignore = None;
            return;
        }
        if self.faults.restart_at.is_some_and(|i| c.starts_with(i)) {
            self.faults.restart_at = None;
            return self.start();
        }
        if let Some((what, with)) = self.faults.refuse.filter(|r| c.starts_with(r.0)) {
            _ = what;
            self.faults.refuse = None;
            return self.answer(with);
        }
        let ready = self.open;
        match c {
            "" => {}
            "AT" | "ATS0=0" | "AT+CTZR=1" | "AT+COPS=3,0" | "AT+CSCS=\"IRA\"" => self.answer("OK"),
            "ATE0" => {
                self.echo = false;
                self.answer("OK");
            }
            "AT+CMEE=1" => {
                self.cmee = 1;
                self.answer("OK");
            }
            "AT+CLIP=1" => {
                self.clip = true;
                self.answer("OK");
            }
            "AT+CREG=1" => {
                self.creg = true;
                self.answer("OK");
            }
            "AT+CEREG=1" => {
                self.cereg = true;
                self.answer("OK");
            }
            "AT+CREG?" => self.answer(&format!("+CREG: {},{}\r\n\r\nOK", u8::from(self.creg), self.stat())),
            "AT+CEREG?" => self.answer(&format!("+CEREG: {},{}\r\n\r\nOK", u8::from(self.cereg), self.stat())),
            "AT+CSQ" => {
                let s = if self.registered.is_some() { self.signal } else { 99 };
                self.answer(&format!("+CSQ: {s},99\r\n\r\nOK"));
            }
            "AT+COPS?" => match self.registered {
                Some(_) => self.answer(&format!("+COPS: 0,0,\"{}\",7\r\n\r\nOK", self.operator)),
                None => self.answer("+COPS: 0\r\n\r\nOK"),
            },
            "AT+CPOF" => {
                self.stop();
                // The answer still comes.
                self.put(self.now, "\r\nOK\r\n");
            }
            "AT+CPIN?" => self.pin_state(),
            "AT+SPIC" => match &self.card {
                Some(c) => self.answer(&format!("+SPIC: {},{},0,10\r\n\r\nOK", c.pin_left, c.puk_left)),
                None => self.error("CME", 10),
            },
            _ if c.starts_with("AT+CPIN=") => self.pin(&c[8..]),
            // Everything below needs the SIM.
            _ if !ready => self.error(if c.contains("CMG") || c.contains("CNMI") { "CMS" } else { "CME" }, 10),
            "AT+CMGF=0" => {
                self.pdu_mode = true;
                self.answer("OK");
            }
            _ if c.starts_with("AT+CPMS=") => {
                let (n, all) = (self.store.len(), self.places);
                self.answer(&format!("+CPMS: {n},{all},{n},{all},{n},{all}\r\n\r\nOK"));
            }
            "AT+CNMI=2,1,0,1,0" => {
                // \[AT\] 9.2.9: a direct report needs the first mode on some platforms.
                self.error("CMS", 303);
            }
            "AT+CNMI=1,1,0,1,0" => {
                self.indicate = (1, 1);
                self.answer("OK");
            }
            "AT+CMGL=4" => {
                assert!(self.pdu_mode);
                let mut all = String::new();
                for (i, (stat, m)) in &mut self.store {
                    let len = m.len() - usize::from(m[0]) - 1;
                    all += &format!("+CMGL: {i},{stat},\"\",{len}\r\n{}\r\n", air::hex(m));
                    *stat = 1;
                }
                self.answer(&(all + "\r\nOK"));
            }
            _ if c.starts_with("AT+CMGR=") => match c[8..].parse().ok().and_then(|i: u16| self.store.get(&i)) {
                Some((stat, m)) => {
                    let len = m.len() - usize::from(m[0]) - 1;
                    self.answer(&format!("+CMGR: {stat},\"\",{len}\r\n{}\r\n\r\nOK", air::hex(m)));
                }
                None => self.error("CMS", 321),
            },
            _ if c.starts_with("AT+CMGD=") => {
                let there = c[8..].parse().is_ok_and(|i: u16| self.store.contains_key(&i));
                if self.faults.sticky {
                    self.error("CMS", 320);
                } else if there {
                    self.store.remove(&c[8..].parse().unwrap());
                    self.answer("OK");
                } else {
                    self.error("CMS", 321);
                }
            }
            _ if c.starts_with("AT+CMGS=") => {
                assert!(self.pdu_mode);
                self.prompt = c[8..].parse().ok();
                self.put(self.now + 5 + self.faults.slow, "\r\n> ");
            }
            "AT+CLCC" => {
                let mut all = String::new();
                for (i, c) in self.calls.iter().enumerate() {
                    let (dir, n) = (u8::from(!c.ours), &c.number);
                    all += &format!("+CLCC: {},{dir},{},0,0,\"{n}\",{}\r\n", i + 1, c.stat, kind(n));
                }
                // A data connection is in the list as well.
                all += "+CLCC: 9,0,0,1,0,\"\",129\r\n";
                self.answer(&(all + "\r\nOK"));
            }
            "ATA" => match self.calls.iter_mut().find(|c| c.stat == 4) {
                Some(c) => {
                    (c.stat, c.since) = (0, self.now);
                    self.answer("OK\r\n\r\nVOICE CALL: BEGIN");
                }
                None => self.answer("NO CARRIER"),
            },
            "AT+CHUP" => {
                let any = self.calls.iter().any(|c| c.stat == 0);
                self.calls.retain(|c| c.stat == 5);
                self.answer(if any { "OK\r\n\r\nVOICE CALL: END: 000033" } else { "OK" });
            }
            "AT+CHLD=0" => {
                let gone = self.calls.iter().filter(|c| c.stat == 5).map(|c| c.number.clone());
                self.busy.extend(gone);
                self.calls.retain(|c| c.stat != 5);
                self.answer("OK");
            }
            _ if c.starts_with("ATD") => {
                let n = c[3..].strip_suffix(';').expect("a call and no data connection").to_string();
                if self.registered.is_none() {
                    return self.error("CME", 30);
                }
                let (since, rang) = (self.now, self.now);
                self.calls.push(Talk { number: n, stat: 2, ours: true, since, rang });
                self.answer("OK");
            }
            _ if c.starts_with("AT+VTS=") => {
                self.tones.push_str(&c[7..]);
                self.answer("OK");
            }
            _ if c.starts_with("AT+CMUT=") => {
                self.muted = c.ends_with('1');
                self.answer("OK");
            }
            _ if c.starts_with("AT+CSDVC=") => self.answer("OK"),
            _ => self.answer("ERROR"),
        }
    }

    fn pin_state(&mut self) {
        let Some(c) = &self.card else { return self.error("CME", 10) };
        let s = match () {
            () if self.open => "READY",
            () if c.pin_left == 0 && c.puk_left == 0 => return self.error("CME", 13),
            () if c.pin_left == 0 => "SIM PUK",
            () => "SIM PIN",
        };
        self.answer(&format!("+CPIN: {s}\r\n\r\nOK"));
    }

    /// 27.007, 8.3: the PIN, or the PUK and a new PIN.
    fn pin(&mut self, codes: &str) {
        let Some(c) = &mut self.card else { return self.error("CME", 10) };
        c.tried.push(codes.into());
        let right = match codes.split_once(',') {
            None if c.pin_left > 0 && !self.open => {
                let right = c.pin == Some(codes);
                c.pin_left = if right { 3 } else { c.pin_left - 1 };
                right
            }
            Some((puk, new)) if c.pin_left == 0 && c.puk_left > 0 => {
                let right = c.puk == puk;
                c.puk_left = if right { 10 } else { c.puk_left - 1 };
                if right {
                    (c.pin, c.pin_left) = (Some(&*String::from(new).leak()), 3);
                }
                right
            }
            _ => return self.error("CME", 3),
        };
        if right {
            self.open = true;
            self.settled = Some(self.now + 1_000);
            self.answer("OK\r\n\r\n+CPIN: READY");
        } else {
            self.error("CME", 16);
        }
    }
}

/// \[AT\] 7.2.6: the type of a number.
fn kind(number: &str) -> u8 {
    match number.as_bytes().first() {
        None => 128,
        Some(b'+') => 145,
        _ => 129,
    }
}
