//! Long messages on their way out: each goes over a link that we open for it,
//! as a resource, and only one at a time.
//!
//! Its text lies in the store and comes over the [`Line`] when it is its turn.
//! Whatever goes wrong, the attempt ends whole: the link is closed, and the
//! next one begins anew with the same id, after the same pauses as with a
//! short message.

use super::Room;
use super::hub::{AGAIN, Core, LINKS, PART, ROUNDS, Slot, UNDER_WAY};
use super::line::{Became, Line, Rng};
use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_rns::link::{Event, MAX_DATA, State};
use hand_rns::lxmf::{self, Draft};
use hand_rns::packet::context;
use hand_rns::resource::{Outgoing, Purpose};
use hand_rns::stamp::{LinkSearch, Work};
use hand_rns::{Address, MTU};

/// Tries for the keys of a link before others have their turn: some
/// milliseconds. It takes 5,800 on average.
const TRIES: u32 = 32;
/// So often in a row the other side may say nothing for some seconds.
const SILENCES: u8 = 6;
/// Between two pictures of how far it is.
const TELL: u64 = 2_000;
/// The largest frame, in bytes on the wire.
const FRAME: usize = 2 * MTU + 2;

/// The place from which one long message goes.
pub struct Outbox<'b> {
    /// The buffer, unless `parts` has it.
    free: Option<&'b mut [u8]>,
    parts: Option<Outgoing<'b>>,
    now: Option<Carried>,
}

struct Carried {
    number: u32,
    to: Address,
    /// `None` while its keys are made.
    link: Option<usize>,
    /// The parts that the other side asks for and that had no room yet, as in
    /// its last request.
    ask: [u8; MAX_DATA],
    ask_len: usize,
    /// It has asked for something.
    asked: bool,
    silences: u8,
    since: u64,
    told: (u8, u64),
}

impl<'b> Outbox<'b> {
    pub fn new(b: &'b mut [u8]) -> Self {
        Self { free: Some(b), parts: None, now: None }
    }

    fn is_on(&self, link: usize) -> bool {
        self.now.as_ref().is_some_and(|c| c.link == Some(link))
    }

    /// There is room for the next one.
    fn clear(&mut self) {
        self.now = None;
        if let Some(p) = self.parts.take() {
            self.free = Some(p.into_buffer());
        }
    }
}

impl Core {
    /// Whatever time brings for the long ones.
    #[inline(never)]
    pub(super) fn go_long<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        slot: &mut Slot<'_>,
        outbox: &mut Outbox<'_>,
        room: &mut Room,
        now: u64,
        rng: &mut Rng,
    ) {
        let Some(c) = &mut outbox.now else { return self.begin_long(line, outbox, room, now, rng) };
        if !self.going.iter().flatten().any(|g| g.number == c.number) {
            // The owner has deleted it, or it is too old.
            return self.end(slot, outbox, now, rng);
        }
        let Some(link) = c.link else {
            if self.out.room() < FRAME {
                return;
            }
            let Some(keys) = self.search.as_mut().and_then(|s| s.step(TRIES)) else { return };
            self.search = None;
            let Ok((i, ask)) = self.node.open_link(&c.to, keys, now) else {
                return self.fail(line, slot, outbox, now, rng);
            };
            // It may have been somebody else's.
            slot.drop_link(i);
            self.whose[i] = None;
            (c.link, c.since) = (Some(i), now);
            self.send(&ask);
            return;
        };
        self.answer(line, slot, outbox, now, rng);
        let (Some(c), Some(p)) = (&mut outbox.now, &outbox.parts) else { return };
        let Some(l) = self.node.link(link) else { return };
        if now.saturating_sub(c.since) < PART + ROUNDS * u64::from(l.round_trip()) || c.ask_len != 0 {
            return;
        }
        (c.since, c.silences) = (now, c.silences + 1);
        let (reached, all) = p.progress();
        let more = match () {
            () if c.silences > SILENCES => return self.fail(line, slot, outbox, now, rng),
            // The greeting may be what was lost: without it the link is not open there.
            () if !c.asked => [l.greeting(rng).ok(), p.offer(l, rng).ok()],
            () if reached == all => [p.ask_proof(l).ok(), None],
            // It asks again by itself.
            () => return,
        };
        more.iter().flatten().for_each(|p| _ = self.send(p));
    }

    /// Takes the next one whose turn it is, if there is one.
    #[inline(never)]
    fn begin_long<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        outbox: &mut Outbox<'_>,
        room: &mut Room,
        now: u64,
        rng: &mut Rng,
    ) {
        for i in 0..self.going.len() {
            let Some(g) = self.going[i].filter(|g| g.long && now >= g.next) else { continue };
            let Some((cost, link_cost)) = self.node.paths.get(&g.to).map(|p| (p.note, p.link_cost)) else { continue };
            if cost != Work::NONE && g.stamp.is_none_or(|(c, _)| c < cost) {
                if g.id.is_none() {
                    let Some(id) = self.written(line, g.number, room).map(|w| w.1) else { return };
                    self.going[i].iter_mut().for_each(|g| g.id = Some(id));
                }
                // Its work is being done. Another one may go meanwhile.
                continue;
            }
            if line.text(g.number, &mut room.out).is_none() {
                return;
            }
            let ours = |l: &mut hand_rns::link::Link| l.asked() && l.state() == State::Open && l.destination == g.to;
            let link = (0..LINKS).find(|i| self.node.link(*i).is_some_and(ours));
            if let Some(g) = &mut self.going[i] {
                (g.tries, g.sent, g.next) = (g.tries + 1, now, UNDER_WAY);
            }
            if link.is_none() {
                self.search = Some(LinkSearch::new(&g.to, link_cost, rng));
            }
            outbox.now = Some(Carried {
                number: g.number,
                to: g.to,
                link,
                ask: [0; MAX_DATA],
                ask_len: 0,
                asked: false,
                silences: 0,
                since: now,
                told: (0, now),
            });
            if let Some(link) = link {
                self.offer(line, link, outbox, room, now, rng);
            }
            return;
        }
    }

    /// The whole message in `room.scratch`: its length and its id. `None` if
    /// its text is not here yet.
    #[inline(never)]
    fn written<M: RawMutex>(&self, line: &Line<M>, number: u32, room: &mut Room) -> Option<(usize, lxmf::Id)> {
        let o = line.with(|s| s.out.iter().flatten().find(|o| o.number == number).copied())?;
        let (content, fields) = line.text(number, &mut room.out)?;
        // Address, time, text and picture only: the id is the same each time.
        let draft = Draft { to: o.to, time: o.time.into(), title: b"", content, fields };
        let (n, id) = draft.write(self.node.identity(), &mut room.scratch).ok()?;
        let stamp = self.going.iter().flatten().find(|g| g.number == number)?.stamp;
        match stamp {
            Some((_, s)) => Some((lxmf::add_stamp(&mut room.scratch, n, &s).ok()?, id)),
            None => Some((n, id)),
        }
    }

    /// The link is open: offers what is to go over it.
    #[inline(never)]
    fn offer<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        link: usize,
        outbox: &mut Outbox<'_>,
        room: &mut Room,
        now: u64,
        rng: &mut Rng,
    ) {
        let Some(c) = &mut outbox.now else { return };
        (c.since, c.told) = (now, (0, now));
        // Without its text the time runs out, and it begins again.
        let Some((n, _)) = self.written(line, c.number, room) else { return };
        let (Some(l), Some(buf)) = (self.node.link(link), outbox.free.take()) else { return };
        let Ok(p) = Outgoing::new(l, &[&room.scratch[..n]], Purpose::Data, buf, rng) else { return };
        let offer = p.offer(l, rng);
        outbox.parts = Some(p);
        offer.iter().for_each(|p| _ = self.send(p));
    }

    /// What comes over a link that is not about a message for us.
    #[expect(clippy::too_many_arguments, reason = "all of `on_link`")]
    #[inline(never)]
    pub(super) fn on_ours<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        i: usize,
        event: Event<'_>,
        slot: &mut Slot<'_>,
        outbox: &mut Outbox<'_>,
        room: &mut Room,
        now: u64,
        rng: &mut Rng,
    ) {
        if !outbox.is_on(i) {
            return;
        }
        match event {
            Event::Opened => {
                // So that they know before the offer whose it is: friends go
                // first there, and hear of what does not fit.
                let we = self.node.identity().clone();
                let we = self.node.link(i).and_then(|l| l.identify(&we, rng).ok());
                we.iter().for_each(|p| _ = self.send(p));
                self.offer(line, i, outbox, room, now, rng);
            }
            Event::Content { context: context::RESOURCE_REQUEST, data } => {
                let (Some(c), Some(p)) = (&mut outbox.now, &mut outbox.parts) else { return };
                if p.wanted(data).is_err() {
                    return;
                }
                c.ask[..data.len()].copy_from_slice(data);
                (c.ask_len, c.asked, c.silences, c.since) = (data.len(), true, 0, now);
                self.answer(line, slot, outbox, now, rng);
            }
            Event::Content { context: context::RESOURCE_REFUSE, data } => {
                if outbox.parts.as_ref().is_some_and(|p| p.hash()[..] == *data) {
                    self.finish(line, slot, outbox, Became::Refused, now, rng);
                }
            }
            Event::ResourceProof(proof) if outbox.parts.as_ref().is_some_and(|p| p.proven(proof)) => {
                self.finish(line, slot, outbox, Became::Delivered, now, rng);
            }
            _ => {}
        }
    }

    /// Sends the parts that were asked for, as many as there is room for.
    #[inline(never)]
    fn answer<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        slot: &mut Slot<'_>,
        outbox: &mut Outbox<'_>,
        now: u64,
        rng: &mut Rng,
    ) {
        let (Some(c), Some(parts)) = (&mut outbox.now, &mut outbox.parts) else { return };
        let ask = c.ask;
        let Some(mut wanted) = Some(&ask[..c.ask_len]).filter(|a| !a.is_empty()).and_then(|a| parts.wanted(a).ok())
        else {
            return;
        };
        while self.out.room() >= FRAME {
            let Some(l) = self.node.link(c.link.unwrap_or(LINKS)) else { return };
            match parts.answer(l, &mut wanted, rng) {
                Ok(Some(p)) => {
                    l.sent(now);
                    c.since = now;
                    self.send(&p);
                }
                Ok(None) => break,
                // It asks without end.
                Err(_) => return self.fail(line, slot, outbox, now, rng),
            }
        }
        c.ask_len = match wanted.left() {
            Some(n) => {
                // The head, and the hashes that are still to be answered.
                let head = if ask[0] == 0xff { 37 } else { 33 };
                c.ask.copy_within(c.ask_len - 4 * n..c.ask_len, head);
                head + 4 * n
            }
            None => 0,
        };
        let (reached, all) = parts.progress();
        let far = (100 * reached / all.max(1)).min(99) as u8;
        let Some(g) = self.going.iter_mut().flatten().find(|g| g.number == c.number) else { return };
        if reached == all && !g.whole {
            // Told once these bytes have left.
            (g.whole, g.mark) = (true, Some(self.put));
        } else if reached < all && far != c.told.0 && now.saturating_sub(c.told.1) >= TELL {
            c.told = (far, now);
            line.tell_became(c.number, Became::Going(far));
        }
    }

    /// The link `i` is no more.
    pub(super) fn lost<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        outbox: &mut Outbox<'_>,
        i: usize,
        now: u64,
        _: &mut Rng,
    ) {
        self.whose[i] = None;
        if outbox.is_on(i) {
            self.again(line, outbox, now);
            outbox.clear();
        }
    }

    /// This attempt came to nothing.
    fn fail<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        slot: &mut Slot<'_>,
        outbox: &mut Outbox<'_>,
        now: u64,
        rng: &mut Rng,
    ) {
        self.again(line, outbox, now);
        self.end(slot, outbox, now, rng);
    }

    /// The next attempt is after a pause.
    fn again<M: RawMutex>(&mut self, line: &Line<M>, outbox: &Outbox<'_>, now: u64) {
        let Some(c) = &outbox.now else { return };
        if let Some(g) = self.going.iter_mut().flatten().find(|g| g.number == c.number) {
            g.next = now + AGAIN[g.tries.saturating_sub(1).min(AGAIN.len() - 1)];
            // All of it may have arrived, and only the proof was lost.
            line.tell_became(g.number, if g.whole { Became::Sent } else { Became::Waiting });
        }
    }

    fn finish<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        slot: &mut Slot<'_>,
        outbox: &mut Outbox<'_>,
        became: Became,
        now: u64,
        rng: &mut Rng,
    ) {
        let Some(c) = &outbox.now else { return };
        line.tell_became(c.number, became);
        self.going.iter_mut().filter(|g| g.is_some_and(|g| g.number == c.number)).for_each(|g| *g = None);
        // The next one for the same person goes the same way.
        let more = self.going.iter().flatten().any(|g| g.long && g.to == c.to && g.next <= now);
        if let Some(p) = outbox.parts.take() {
            outbox.free = Some(p.into_buffer());
        }
        if more {
            outbox.clear();
        } else {
            self.end(slot, outbox, now, rng);
        }
    }

    /// Closes the link, unless something comes over it, and makes room. What was
    /// not finished is called off.
    #[inline(never)]
    fn end(&mut self, slot: &Slot<'_>, outbox: &mut Outbox<'_>, now: u64, rng: &mut Rng) {
        self.search = None;
        if let Some(i) = outbox.now.as_ref().and_then(|c| c.link)
            && let Some(l) = self.node.link(i)
        {
            l.sent(now);
            let stop = outbox.parts.as_ref().and_then(|p| p.cancel(l, rng).ok());
            let close = if slot.is_on(i) { None } else { l.close(rng).ok() };
            // Without a key there is nobody to tell.
            let open = l.state() != State::Asking;
            stop.iter().chain(&close).filter(|_| open).for_each(|p| _ = self.send(p));
        }
        outbox.clear();
    }
}
