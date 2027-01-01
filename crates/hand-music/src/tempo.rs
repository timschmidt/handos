//! Slower and faster with the pitch kept, in the memory that the decoder
//! leaves.

use hand_dsp::Stretch;

/// Percent of the song's own speed.
pub const NORMAL: u16 = 100;
/// Frames that come out at once.
const PIECE: usize = 64;

/// Between the samples of a song and the ring. At its own speed it is not in
/// the way at all, and the samples stay as they are.
pub(crate) struct Tempo<'m> {
    memory: &'m mut [u8],
    on: bool,
    pub out: [[i16; 2]; PIECE],
}

impl<'m> Tempo<'m> {
    pub fn new(memory: &'m mut [u8]) -> Self {
        Self { memory, on: false, out: [[0; 2]; PIECE] }
    }

    /// Begins anew with sound of this rate. The speed that it will have: the
    /// normal one if the decoder has left too little memory.
    pub fn begin(&mut self, rate: u32, speed: u16) -> u16 {
        self.on = speed != NORMAL
            && Stretch::new_in(self.memory).is_some_and(|mut s| {
                s.set_speed(speed);
                s.set_format(rate, 2)
            });
        if self.on { speed } else { NORMAL }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Takes from `frames` what there is room for, and makes [`out`](Self::out)
    /// of it: frames taken and made. None of both: give it more.
    pub fn turn(&mut self, frames: &[[i16; 2]]) -> (usize, usize) {
        let Some(mut s) = Stretch::find(self.memory) else { return (frames.len(), 0) };
        let took = s.push(frames.as_flattened()) / 2;
        (took, s.pull(self.out.as_flattened_mut()) / 2)
    }

    /// Nothing follows: now [`turn`](Self::turn) gives out the rest.
    pub fn end(&mut self) {
        if let Some(mut s) = Stretch::find(self.memory) {
            s.end();
        }
    }
}
