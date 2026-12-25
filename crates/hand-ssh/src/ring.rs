//! What the server sent and the application has not read yet.

use heapless::Deque;
use zeroize::Zeroize;

/// Where received bytes came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    /// Standard output, or the only stream there is.
    Out,
    /// Standard error of a command that runs without a terminal.
    Err,
    /// Text of the server before the login: its banner.
    /// Like all text from a server it may hold control characters.
    Message,
}

/// Changes of stream that fit. More make the sender wait, nothing is lost.
const RUNS: usize = 16;

/// A byte queue that remembers which stream each run of bytes belongs to.
pub(crate) struct Ring<'a> {
    buf: &'a mut [u8],
    start: usize,
    len: usize,
    runs: Deque<(Stream, usize), RUNS>,
}

impl<'a> Ring<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, start: 0, len: 0, runs: Deque::new() }
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn free(&self) -> usize {
        self.buf.len() - self.len
    }

    /// Forget everything, leaving no trace of it.
    pub fn wipe(&mut self) {
        self.buf.zeroize();
        self.start = 0;
        self.len = 0;
        self.runs.clear();
    }

    /// Whether bytes of `stream` can be added, given that there is space.
    pub fn accepts(&self, stream: Stream) -> bool {
        !self.runs.is_full() || self.runs.back().is_some_and(|r| r.0 == stream)
    }

    /// The next piece of free space. Follow with [`Self::added`].
    pub fn space(&mut self) -> &mut [u8] {
        let cap = self.buf.len();
        if self.len == cap {
            return &mut [];
        }
        let at = (self.start + self.len) % cap;
        let end = if at < self.start { self.start } else { cap };
        &mut self.buf[at..end]
    }

    /// `n` bytes of `stream` were put into [`Self::space`].
    pub fn added(&mut self, stream: Stream, n: usize) {
        debug_assert!(n <= self.free() && self.accepts(stream));
        if n == 0 {
            return;
        }
        self.len += n;
        match self.runs.back_mut() {
            Some(r) if r.0 == stream => r.1 += n,
            _ => {
                let _ = self.runs.push_back((stream, n));
            }
        }
    }

    /// Adds as much of `data` as there is space for.
    pub fn push(&mut self, stream: Stream, mut data: &[u8]) {
        while !data.is_empty() && self.accepts(stream) {
            let to = self.space();
            let n = to.len().min(data.len());
            if n == 0 {
                return;
            }
            to[..n].copy_from_slice(&data[..n]);
            self.added(stream, n);
            data = &data[n..];
        }
    }

    #[cfg(test)]
    pub fn next_stream(&self) -> Option<Stream> {
        self.runs.front().map(|r| r.0)
    }

    /// Takes bytes of one stream. `(0, _)` if there are none.
    pub fn read(&mut self, out: &mut [u8]) -> (usize, Stream) {
        let Some(run) = self.runs.front_mut() else {
            return (0, Stream::Out);
        };
        let stream = run.0;
        let n = run.1.min(out.len());
        let first = n.min(self.buf.len() - self.start);
        out[..first].copy_from_slice(&self.buf[self.start..self.start + first]);
        out[first..n].copy_from_slice(&self.buf[..n - first]);
        run.1 -= n;
        if run.1 == 0 {
            self.runs.pop_front();
        }
        self.len -= n;
        self.start = if self.len == 0 { 0 } else { (self.start + n) % self.buf.len() };
        (n, stream)
    }
}

impl Drop for Ring<'_> {
    fn drop(&mut self) {
        self.wipe();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Rng;
    use std::collections::VecDeque;

    /// Against a queue of single bytes with their stream.
    #[test]
    fn same_as_a_simple_queue() {
        let mut rng = Rng(1);
        let mut buf = [0; 37];
        let mut ring = Ring::new(&mut buf);
        let mut slow: VecDeque<(Stream, u8)> = VecDeque::new();
        for _ in 0..20_000 {
            if rng.below(2) == 0 {
                let s = [Stream::Out, Stream::Err, Stream::Message][rng.below(3) as usize];
                if ring.accepts(s) {
                    let data: Vec<u8> = (0..rng.below(20)).map(|_| rng.below(256) as u8).collect();
                    let n = data.len().min(ring.free());
                    ring.push(s, &data);
                    slow.extend(data[..n].iter().map(|b| (s, *b)));
                }
            } else {
                let mut out = vec![0; rng.below(30) as usize];
                let (n, s) = ring.read(&mut out);
                let run = slow.iter().take_while(|e| e.0 == slow[0].0).count();
                assert_eq!(n, run.min(out.len()));
                for b in &out[..n] {
                    assert_eq!(slow.pop_front(), Some((s, *b)));
                }
            }
            assert_eq!(ring.len(), slow.len());
            assert_eq!(ring.next_stream(), slow.front().map(|e| e.0));
        }
        ring.wipe();
        drop(ring);
        assert_eq!(buf, [0; 37]);
    }

    /// Many changes of stream fill the list of runs, not the buffer.
    #[test]
    fn refuses_rather_than_mixes() {
        let mut buf = [0; 100];
        let mut ring = Ring::new(&mut buf);
        let mut n = 0;
        for i in 0..50 {
            let s = if i % 2 == 0 { Stream::Out } else { Stream::Err };
            if !ring.accepts(s) {
                break;
            }
            ring.push(s, &[i]);
            n += 1;
        }
        assert_eq!(n, RUNS);
        let mut out = [0; 9];
        assert_eq!(ring.read(&mut out), (1, Stream::Out));
        assert!(ring.accepts(Stream::Out));
    }
}
