//! Real music in the simulator: `hand-music` on its card, and for whoever asks
//! the sound itself, through the program `aplay` of this PC.

use crate::card::Card;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as Raw;
use hand_apps::services::Player as _;
use hand_fs::Volume;
use hand_fs::host::block_on;
use hand_music::{ARENA, Deck, FRAMES, Memory, Out, Reader, STREAM, Shelf, Speaker};
use hand_system::Music;
use std::io::Write;
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicU32;
use std::task::{Context, Waker};

/// The parts of the player that are tasks of their own on the device.
pub struct Jukebox {
    pub deck: &'static Deck<'static, Raw>,
    pub reader: Reader<'static, Raw>,
    engine: Pin<Box<dyn Future<Output = ()>>>,
    speaker: Speaker<'static, Raw>,
    rate: u32,
    /// Until when sound was taken out, in milliseconds.
    played: u64,
    /// What plays it, if it is to be heard.
    loud: Option<Option<Child>>,
    /// The sound itself, for whoever plays it otherwise.
    pub sound: Option<Sound>,
    /// The loudest sample since somebody asked.
    pub peak: i32,
}

/// Left and right in turn, and how many of such pairs make a second. Whoever
/// takes it out leaves it empty.
#[derive(Clone, Debug, Default)]
pub struct Sound {
    pub rate: u32,
    pub samples: Vec<i16>,
}

/// So much sound waits at most, in samples: nobody fetches it.
const WAITS: usize = 48_000 * 2 * 2;

/// Steps with the card in one go: more than a real card has time for, but the
/// time here comes in pieces of a tenth of a second.
const STEPS: usize = 60;

impl Jukebox {
    /// The player, and its half for the screens.
    #[must_use]
    pub fn new() -> (Music<'static>, Self) {
        // For as long as the program runs, as in a `static`.
        let stream = vec![0; STREAM].leak();
        let frames = (0..FRAMES).map(|_| AtomicU32::new(0)).collect::<Vec<_>>().leak();
        let deck: &'static Deck<'static, Raw> = Box::leak(Box::new(Deck::new(Memory { stream, frames })));
        let mut engine = deck.engine(vec![0; ARENA].leak(), Box::leak(Box::default()));
        let own = Self {
            deck,
            reader: deck.reader(Box::leak(Box::<Shelf>::default())),
            engine: Box::pin(async move {
                engine.run().await;
            }),
            speaker: deck.speaker(),
            rate: 44_100,
            played: 0,
            loud: None,
            sound: None,
            peak: 0,
        };
        (deck.music(), own)
    }

    /// The sound is to be heard from here on.
    pub fn listen(&mut self) {
        self.loud = Some(None);
    }

    /// Lets the player work until `ms`. True if the screens have something new.
    pub fn run(&mut self, music: &Music<'static>, card: Option<&mut Volume<'static, Card>>, ms: u64) -> bool {
        let mut news = false;
        if let Some(card) = card {
            for _ in 0..STEPS {
                let did = block_on(self.reader.step(card, ms as u32));
                news |= did.changed;
                self.decode();
                if !did.more {
                    break;
                }
            }
        }
        let second = self.played / 1000 != ms / 1000;
        // After a long rest there is nothing to catch up with.
        self.played = self.played.max(ms.saturating_sub(1000));
        while self.played + 10 <= ms {
            self.played += 10;
            self.play();
            self.decode();
        }
        news || (second && music.track().is_some_and(|t| !t.paused))
    }

    /// As long as there is room for sound, and bytes to make it from.
    fn decode(&mut self) {
        for _ in 0..200 {
            _ = self.engine.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        }
    }

    /// Ten milliseconds.
    fn play(&mut self) {
        let mut sound = vec![0; self.rate as usize / 100 * 2];
        if let Out::Rate(r) = self.speaker.fill(&mut sound, self.rate) {
            self.rate = r;
            if let Some(p) = &mut self.loud {
                end(p.take());
            }
            sound = vec![0; r as usize / 100 * 2];
            self.speaker.fill(&mut sound, r);
        }
        self.peak = sound.iter().map(|s| (s >> 16).abs()).fold(self.peak, i32::max);
        if let Some(s) = &mut self.sound {
            if s.rate != self.rate || s.samples.len() > WAITS {
                *s = Sound { rate: self.rate, samples: Vec::new() };
            }
            s.samples.extend(sound.iter().map(|s| (s >> 16) as i16));
        }
        let Some(program) = &mut self.loud else { return };
        if program.is_none() {
            let rate = self.rate.to_string();
            let args = ["-q", "-t", "raw", "-f", "S16_LE", "-c", "2", "-r", &rate];
            let new = Command::new("aplay").args(args).stdin(Stdio::piped()).spawn();
            *program = new.inspect_err(|e| eprintln!("hand-sim: no sound, aplay does not start: {e}")).ok();
        }
        let bytes: Vec<u8> = sound.iter().flat_map(|s| ((s >> 16) as i16).to_le_bytes()).collect();
        let pipe = program.as_mut().and_then(|p| p.stdin.as_mut());
        if pipe.is_none_or(|p| p.write_all(&bytes).is_err()) {
            // It is gone: silence from here on.
            end(program.take());
            self.loud = None;
        }
    }
}

/// Lets it play what it has.
fn end(program: Option<Child>) {
    if let Some(mut p) = program {
        drop(p.stdin.take());
        _ = p.wait();
    }
}

impl Drop for Jukebox {
    fn drop(&mut self) {
        end(self.loud.take().flatten());
    }
}
