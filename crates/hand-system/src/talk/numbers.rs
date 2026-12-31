//! Text messages: whoever has a phone number, and the calls that were. Their conversations are places in the same
//! tables as those of the two networks, after them. Without the feature `cellular` there are none of these places, and
//! nothing of this is in the firmware.
//!
//! Names are not kept here: a number has the name that the owner's contacts give it, and none if that contact is
//! private and closed.
#![cfg_attr(not(feature = "cellular"), allow(dead_code))]

use super::{Delivery, Kept, POST, SOON_MS, Str, Talk};
use crate::post::FRIENDS;
use hand_apps::services::{CallKind, PastCall};
use hand_pim::phone::Digits;

/// Whether there is any of this.
pub(super) const CELLULAR: bool = cfg!(feature = "cellular");
/// Conversations by text message.
pub const NUMBERS: usize = if CELLULAR { 48 } else { 0 };
/// Where they begin.
pub(super) const TEXTS: usize = POST + FRIENDS;
/// So many are always for those whom the owner has not answered: whoever writes next finds a place.
const OTHERS: usize = 8;
/// Calls that are remembered.
const CALLS: usize = if CELLULAR { 24 } else { 0 };

const VERSION: u8 = 1;
/// The longest record of [`Calls`].
pub(super) const RECORD: usize = 3 + 24 * (10 + 24);

pub(super) const fn is_text(chat: usize) -> bool {
    CELLULAR && chat >= TEXTS
}

#[derive(Clone, Copy)]
pub(crate) struct Number {
    /// As it came from the network or from the owner, without spaces. Some senders have a name instead.
    pub number: Str<24>,
    /// Who that is, and the state of the contacts at which they were asked.
    person: Str<32>,
    asked: Option<u32>,
    /// The owner has written there.
    pub lasting: bool,
}

/// Only what can be dialled of a number that somebody typed; empty if there is something else in it.
#[must_use]
pub fn plain(number: &str) -> Str<24> {
    let mut out = Str::new();
    for c in number.trim().chars().filter(|c| !matches!(c, ' ' | '-' | '/' | '(' | ')' | '.')) {
        if !(c.is_ascii_digit() || c == '+' && out.is_empty()) || out.len() > 20 {
            return Str::new();
        }
        out.push(c);
    }
    if out == "+" { Str::new() } else { out }
}

/// The digits, if it is a number and no name.
fn digits(number: &str) -> Option<Digits> {
    let n = plain(number);
    (!n.is_empty()).then(|| Digits::new(&n))
}

#[derive(Clone, Copy)]
pub(crate) struct Past {
    pub number: Str<24>,
    pub kind: CallKind,
    /// Seconds since 1970, 0 if nobody knew.
    pub at: u32,
    pub seconds: u32,
}

/// The last calls, the newest first.
pub(crate) struct Calls {
    pub list: [Option<Past>; CALLS],
    /// Nobody took so many of them, and the owner has not seen that.
    pub missed: u8,
    /// The store's number, 0 if it has none, and whether it has this one.
    pub stored: u32,
    pub unsaved: bool,
}

impl Calls {
    pub const NEW: Self = Self { list: [None; CALLS], missed: 0, stored: 0, unsaved: false };

    /// Version, missed, how many; then of each: kind, time, length, and the number with its length in front.
    pub fn write<'b>(&self, out: &'b mut [u8; RECORD]) -> &'b [u8] {
        let mut n = 3;
        for p in self.list.iter().flatten() {
            let (at, seconds, number) = (p.at.to_le_bytes(), p.seconds.to_le_bytes(), p.number.as_bytes());
            for part in [&[p.kind as u8][..], &at, &seconds, &[number.len() as u8], number] {
                out[n..n + part.len()].copy_from_slice(part);
                n += part.len();
            }
        }
        out[..3].copy_from_slice(&[VERSION, self.missed, self.list.iter().flatten().count() as u8]);
        &out[..n]
    }

    /// What cannot be read is no call.
    pub fn read(b: &[u8]) -> Self {
        let mut all = Self::NEW;
        let Some((&[VERSION, missed, count], mut rest)) = b.split_first_chunk() else { return all };
        all.missed = missed;
        for slot in all.list.iter_mut().take(count.into()) {
            let Some((&[kind, a, b, c, d, e, f, g, h, len], more)) = rest.split_first_chunk() else { break };
            let Some((number, more)) = more.split_at_checked(len.into()) else { break };
            let kind = match kind {
                0 => CallKind::Out,
                1 => CallKind::In,
                _ => CallKind::Missed,
            };
            let number = core::str::from_utf8(number).unwrap_or("").into();
            let (at, seconds) = (u32::from_le_bytes([a, b, c, d]), u32::from_le_bytes([e, f, g, h]));
            (*slot, rest) = (Some(Past { number, kind, at, seconds }), more);
        }
        all
    }
}

impl Talk<'_> {
    pub(crate) fn number(&self, chat: usize) -> Option<&Number> {
        self.kept.numbers.get(chat.checked_sub(TEXTS)?)?.as_ref()
    }

    fn number_mut(&mut self, chat: usize) -> Option<&mut Number> {
        self.kept.numbers.get_mut(chat.checked_sub(TEXTS)?)?.as_mut()
    }

    pub(super) fn remove_number(&mut self, chat: usize) {
        if let Some(n) = chat.checked_sub(TEXTS).and_then(|i| self.kept.numbers.get_mut(i)) {
            *n = None;
        }
    }

    /// The name of a conversation. Two people of the same name, or two numbers of one, have the end of the number
    /// behind it. Nobody on the other networks is compared with them: these names are the owner's own.
    pub(super) fn text_name(&self, chat: usize) -> Str<32> {
        let Some(n) = self.number(chat) else { return Str::new() };
        if n.person.is_empty() {
            return n.number.as_str().into();
        }
        if self.kept.numbers.iter().flatten().filter(|o| o.person == n.person).count() < 2 {
            return n.person;
        }
        let (short, end) = (super::UI_BOLD.fit(&n.person, 90).0, n.number.len().saturating_sub(6));
        super::text!("{} …{}", short.trim_end(), n.number.get(end..).unwrap_or(""))
    }

    pub(super) fn is_known(&self, chat: usize) -> bool {
        self.number(chat).is_some_and(|n| n.lasting || !n.person.is_empty())
    }

    /// The conversation with this number, however it is written.
    fn with_number(&self, number: &str) -> Option<usize> {
        let all = || self.kept.numbers.iter().enumerate().filter_map(|(i, n)| Some((TEXTS + i, n.as_ref()?)));
        let same = all().find(|(_, n)| n.number == *number);
        let found = same.or_else(|| {
            let d = digits(number)?;
            all().find(|(_, n)| digits(&n.number).is_some_and(|o| o.compare(&d).is_some()))
        });
        found.map(|f| f.0)
    }

    /// Gives this number a place. The oldest conversation that the owner never answered makes room, one with a contact
    /// last. There always is one of those, see [`OTHERS`].
    pub(super) fn seat_number(&mut self, number: &str, lasting: bool) -> Option<usize> {
        let mut best: Option<((bool, bool, bool, u32), usize)> = None;
        for (i, there) in self.kept.numbers.iter().enumerate() {
            let chat = TEXTS + i;
            let r = &self.kept.rooms[chat];
            let rank = match there {
                None => (false, false, false, 0),
                Some(n) if n.lasting => continue,
                Some(n) => (true, !n.person.is_empty(), r.unread > 0, r.turn),
            };
            if best.is_none_or(|b| rank < b.0) {
                best = Some((rank, chat));
            }
        }
        let chat = best?.1;
        self.forget(chat);
        self.kept.rooms[chat].taken = true;
        *self.kept.numbers.get_mut(chat - TEXTS)? =
            Some(Number { number: number.into(), person: Str::new(), asked: None, lasting: false });
        if lasting {
            self.keep_number(chat);
        }
        Some(chat)
    }

    /// The owner writes there: it stays, as long as there are places for others.
    pub(super) fn keep_number(&mut self, chat: usize) {
        let free = self.kept.numbers.iter().flatten().filter(|n| !n.lasting).count();
        let free = free + self.kept.numbers.iter().filter(|n| n.is_none()).count();
        if free > OTHERS
            && let Some(n) = self.number_mut(chat)
        {
            n.lasting = true;
        }
    }

    /// The conversation with a number that the owner has typed or chosen.
    pub(crate) fn text_to(&mut self, number: &str) -> Option<u32> {
        let number = plain(number);
        if !self.open || number.is_empty() {
            return None;
        }
        let chat = match self.with_number(&number) {
            Some(c) => c,
            None => self.seat_number(&number, true)?,
        };
        if self.node_leaves(chat) {
            self.leaving = None;
        }
        self.keep_number(chat);
        self.touch(chat, SOON_MS);
        Some(self.id_of(chat))
    }

    pub(crate) fn number_of(&self, chat: u32) -> Str<24> {
        self.seat(chat).and_then(|c| self.number(c)).map_or(Str::new(), |n| n.number)
    }

    /// The next number whose name is to be looked up, as the contacts have changed since.
    pub(crate) fn unnamed(&self, contacts: u32) -> Option<(usize, Str<24>)> {
        let all = self.kept.numbers.iter().enumerate();
        all.filter_map(|(i, n)| Some((TEXTS + i, n.as_ref()?)))
            .find(|(_, n)| n.asked != Some(contacts))
            .map(|(c, n)| (c, n.number))
    }

    /// Who that is; empty if nobody knows. True if it was another name before.
    pub(crate) fn set_person(&mut self, chat: usize, person: &str, contacts: u32) -> bool {
        let Some(n) = self.number_mut(chat) else { return false };
        let was = core::mem::replace(&mut n.person, person.into());
        n.asked = Some(contacts);
        was != n.person
    }

    /// A text of the owner. It is given to the modem once it is stored.
    pub(super) fn say_to_number(&mut self, chat: usize, text: &str) -> bool {
        if self.number(chat).is_none() {
            return false;
        }
        if self.is_hidden(chat) {
            self.let_go();
        }
        let (at, delivery) = (self.now.unix, Some(Delivery::Waiting));
        self.keep(Kept { chat: chat as u8, text: text.into(), at, sent: at, delivery, ..Kept::NEW });
        self.keep_number(chat);
        self.touch(chat, 0);
        true
    }

    // -- Calls --------------------------------------------------------------------

    pub(crate) fn add_call(&mut self, p: Past) {
        let c = &mut self.kept.calls;
        c.list.rotate_right(1);
        if let Some(first) = c.list.first_mut() {
            *first = Some(p);
        }
        c.missed = c.missed.saturating_add(u8::from(p.kind == CallKind::Missed));
        c.unsaved = true;
    }

    pub(crate) fn past_calls(&self) -> usize {
        self.kept.calls.list.iter().flatten().count()
    }

    /// Without the name.
    pub(crate) fn past_call(&self, i: usize) -> Option<PastCall> {
        let p = self.kept.calls.list.iter().flatten().nth(i)?;
        // A begun minute counts, as for whoever is paid for it.
        let (at, minutes) = (self.local(p.at), p.seconds.div_ceil(60).min(u16::MAX.into()) as u16);
        Some(PastCall { who: Str::new(), number: p.number, kind: p.kind, minutes, at })
    }

    pub(crate) fn missed_calls(&self) -> u32 {
        self.kept.calls.missed.into()
    }

    pub(crate) fn see_missed(&mut self) {
        let c = &mut self.kept.calls;
        c.unsaved |= core::mem::take(&mut c.missed) > 0;
    }
}

#[cfg(feature = "cellular")]
mod carry {
    use super::super::{AHEAD, Freshness, LINES, TOO_OLD};
    use super::{Delivery, Kept, SOON_MS, Talk, is_text};
    use crate::cell::{Line, Piece};
    use embassy_sync::blocking_mutex::raw::RawMutex;
    use hand_apps::Notice;
    use hand_cell::{Body, Fate};

    impl Talk<'_> {
        /// Carries text messages to and from the modem. The screens should hear of the notice.
        pub(crate) fn exchange_cell<M: RawMutex>(
            &mut self,
            line: &Line<M>,
            words: &hand_apps::strings::Strings,
        ) -> Option<Notice> {
            line.set_world(self.open, self.now.unix, self.now.ms);
            let mut news = None;
            while let Some((number, fate)) = line.became() {
                let to = match fate {
                    Fate::Later => Delivery::Waiting,
                    Fate::Sent => Delivery::Sent,
                    Fate::Perhaps => Delivery::Perhaps,
                    Fate::Delivered => Delivery::Delivered,
                    Fate::Refused | Fate::Undelivered => Delivery::Failed,
                };
                if let Some(i) = self.oldest(|k| k.stored == number && is_text(k.chat.into())) {
                    self.change(i, |k| k.delivery = Some(to));
                    news = Some(Notice::Changed);
                }
            }
            while let Some(p) = line.piece() {
                let n = self.number_writes(&p, words);
                if matches!(n, Notice::Message { .. }) || news.is_none() {
                    news = Some(n);
                }
            }
            let new = |k: &Kept| k.unsaved && k.delivery.is_none() && is_text(k.chat.into());
            line.set_kept(!self.kept.lines.iter().flatten().any(new));
            self.give_text(line);
            news
        }

        fn number_writes(&mut self, p: &Piece, words: &hand_apps::strings::Strings) -> Notice {
            let chat = self.with_number(&p.from).or_else(|| self.seat_number(&p.from, false));
            let Some(chat) = chat else { return Notice::Changed };
            // From abroad only the long form of a number reaches anybody.
            if let Some(n) = self.number_mut(chat).filter(|n| p.from.starts_with('+') && !n.number.starts_with('+')) {
                n.number = p.from;
                self.touch(chat, SOON_MS);
            }
            if self.is_hidden(chat) {
                self.let_go();
            }
            let text = match p.how {
                Body::Data => words.text_data.into(),
                _ => p.text,
            };
            // It comes again if the power went before the modem could delete it.
            if p.part == 0 {
                let same = |k: &Kept| k.delivery.is_none() && p.sent != 0 && k.sent == p.sent && k.text == text;
                let repeated = self.lines(chat).any(same);
                self.repeated = repeated;
            }
            if self.repeated {
                return Notice::Changed;
            }
            let Some(r) = self.kept.rooms.get_mut(chat) else { return Notice::Changed };
            r.unread += 1;
            if r.unread == 1 {
                r.read = r.read.max(r.last_stored);
            }
            let quiet = r.notify >= 2 || p.part > 0;
            let at = self.now.unix;
            let ahead = at != 0 && p.sent > at.saturating_add(AHEAD);
            let fresh = if ahead { Freshness::Ahead } else { Freshness::New };
            let sent = if p.sent == 0 { at } else { p.sent };
            self.keep(Kept { chat: chat as u8, text, at, sent, fresh, ..Kept::NEW });
            self.touch(chat, SOON_MS);
            if quiet {
                return Notice::Changed;
            }
            // A contact has not been looked up yet for a number that is new here.
            Notice::Message {
                from: self.name(chat),
                text: text.as_str().into(),
                chat: self.id_of(chat),
                stranger: false,
            }
        }

        /// Gives the modem the next text, once it says that it can send one. That it was given is written down before:
        /// after a power cut nobody else knows. One at a time.
        fn give_text<M: RawMutex>(&mut self, line: &Line<M>) {
            let mine = |k: &Kept| is_text(k.chat.into()) && k.stored != 0;
            if let Some(i) = self.oldest(|k| mine(k) && k.delivery == Some(Delivery::Sending)) {
                let Some(k) = self.kept.lines[i] else { return };
                if line.has(k.stored) {
                    // The modem cannot send now after all, and has not taken it.
                    if !line.asks() && line.take_back(k.stored) {
                        self.change(i, |k| k.delivery = Some(Delivery::Waiting));
                    }
                } else if !line.asks() {
                    self.change(i, |k| k.delivery = Some(Delivery::Waiting));
                } else if !k.unsaved
                    && let Some(n) = self.number(k.chat.into())
                {
                    line.give(k.stored, &n.number, &k.text);
                }
                return;
            }
            if !line.asks() {
                return;
            }
            let next = self.next;
            for i in (0..LINES).map(|i| (next + i) % LINES) {
                let Some(k) = self.kept.lines[i].as_ref().filter(|k| mine(k) && k.delivery == Some(Delivery::Waiting))
                else {
                    continue;
                };
                if self.is_hidden(k.chat.into()) {
                    continue;
                }
                let late = k.at != 0 && self.now.unix.saturating_sub(k.at) > TOO_OLD;
                self.change(i, |k| k.delivery = Some(if late { Delivery::Failed } else { Delivery::Sending }));
                if !late {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_as_people_write_them() {
        assert_eq!(plain("+44 (555) 01-63"), "+445550163");
        assert_eq!(plain("0555/0163"), "05550163");
        for no in ["", "+", "Example", "*100#", "12+3", "0123456789012345678901"] {
            assert_eq!(plain(no), "", "{no}");
        }
    }

    #[cfg(feature = "cellular")]
    #[test]
    fn calls_come_back_from_the_store() {
        let mut all = Calls::NEW;
        for (i, slot) in all.list.iter_mut().enumerate() {
            let kind = [CallKind::Out, CallKind::In, CallKind::Missed][i % 3];
            *slot = Some(Past { number: "+12345678901234567890".into(), kind, at: i as u32, seconds: 70_000 });
        }
        all.missed = 8;
        let mut room = [0; RECORD];
        let b = all.write(&mut room);
        let back = Calls::read(b);
        assert_eq!((back.missed, back.list.iter().flatten().count()), (8, CALLS));
        let p = back.list[5].unwrap();
        assert_eq!(
            (p.number.as_str(), p.kind, p.at, p.seconds),
            ("+12345678901234567890", CallKind::Missed, 5, 70_000)
        );
        for n in 0..b.len() {
            assert!(Calls::read(&b[..n]).list.iter().flatten().count() < CALLS, "{n}");
        }
        assert_eq!(Calls::read(&[9, 1, 1]).missed, 0, "of a later version");
    }
}
