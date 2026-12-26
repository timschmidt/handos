//! Real music in the simulator: `hand-music` on its card, and for whoever asks
//! the sound itself, through the program `aplay` of this PC.
//!
//! The services of `hand-system` have no place for the player yet. Until they
//! do, [`Invented`] stands where the invented data stands alone otherwise,
//! and answers for the player only.

use crate::card::Card;
use embassy_sync::blocking_mutex::raw::NoopRawMutex as Raw;
use hand_apps::fake::Fake;
use hand_apps::services::{
    Action, Album, Battery, CHART, CalcState, Call, City, Clocks, Crash, DateTime, Device, Flag, Info, Level, Network,
    Part, PartRow, PastCall, Phone, Player, PlayerKey, Power, Pref, Radio, RadioState, Radios, Request, Sense, Sensors,
    Settings, Space, Stopwatch, Tape, Timer, Track, UsbUse, Wake,
};
use hand_fs::Volume;
use hand_fs::host::block_on;
use hand_music::{ARENA, Deck, FRAMES, Memory, Music, Out, Reader, STREAM, Shelf, Speaker};
use hand_ui::Str;
use std::io::Write;
use std::ops::{Deref, DerefMut};
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicU32;
use std::task::{Context, Waker};

/// Invented data, and the real player.
pub struct Invented {
    pub fake: Fake,
    pub music: Music<'static, Raw>,
}

impl Deref for Invented {
    type Target = Fake;
    fn deref(&self) -> &Fake {
        &self.fake
    }
}

impl DerefMut for Invented {
    fn deref_mut(&mut self) -> &mut Fake {
        &mut self.fake
    }
}

macro_rules! forward {
    ($to:ident: $tr:ident { $(&$f:ident($($a:ident: $t:ty),*) $(-> $r:ty)?;)* } { $($g:ident($($b:ident: $u:ty),*);)* }) => {
        impl $tr for Invented {
            $(fn $f(&self $(, $a: $t)*) $(-> $r)? { $tr::$f(&self.$to $(, $a)*) })*
            $(fn $g(&mut self $(, $b: $u)*) { $tr::$g(&mut self.$to $(, $b)*); })*
        }
    };
}

forward!(music: Player {
    &track() -> Option<Track>;
    &queued(i: usize) -> Option<Str<64>>;
    &albums() -> usize;
    &album(i: usize) -> Option<Album>;
} {
    player_key(k: PlayerKey);
    play_queued(i: usize);
    play_album(i: usize, shuffle: bool);
});
forward!(fake: Device {
    &now() -> DateTime;
    &knows_time() -> bool;
    &version() -> &str;
    &started() -> u8;
    &has(p: Part) -> bool;
    &flag(f: Flag) -> bool;
    &level(l: Level) -> i32;
    &setting(page: usize) -> Str<32>;
    &on_usb() -> bool;
} {
    set_flag(f: Flag, on: bool);
    set_level(l: Level, v: i32);
    act(a: Action);
    set_usb(u: UsbUse);
});
forward!(fake: Power {
    &battery() -> Battery;
    &history(out: &mut [u8]) -> usize;
} {});
forward!(fake: Radios {
    &radio(r: Radio) -> RadioState;
    &networks() -> usize;
    &network(i: usize) -> Option<Network>;
} {
    set_radio(r: Radio, on: bool);
    join(i: usize, password: &str);
});
forward!(fake: Phone {
    &call() -> Option<Call>;
    &past_calls() -> usize;
    &past_call(i: usize) -> Option<PastCall>;
    &whose(number: &str) -> Str<48>;
} {
    dial(number: &str);
    hang_up();
    set_call(muted: bool, speaker: bool);
    tone(key: char);
});
forward!(fake: Settings {
    &pref(p: Pref) -> i32;
    &info(i: Info) -> Str<48>;
    &mesh_name() -> Str<32>;
    &card_space() -> Option<Space>;
    &inner_space() -> Space;
    &used(what: usize) -> Option<u32>;
    &part(i: usize) -> Option<PartRow>;
    &crash() -> Option<Crash>;
} {
    set_pref(p: Pref, v: i32);
    set_clock(t: DateTime);
    set_mesh_name(name: &str);
    request(r: Request);
});
forward!(fake: Clocks {
    &city(i: usize) -> Option<City>;
    &wake(i: usize) -> Option<Wake>;
    &timer() -> Timer;
    &stopwatch() -> Stopwatch;
    &lap(i: usize) -> (u32, u32);
} {
    set_wake(i: usize, w: &Wake);
    start_timer(seconds: u32);
    pause_timer(pause: bool);
    run_stopwatch(run: bool);
    add_lap();
    reset_stopwatch();
});
forward!(fake: Sensors {
    &reading(s: Sense) -> [Option<i32>; 3];
    &chart(s: Sense, k: usize, out: &mut [i8; CHART]) -> bool;
    &sensors_held() -> bool;
} {
    hold_sensors(on: bool);
});
forward!(fake: Tape {
    &calc() -> CalcState;
    &tape(back: usize) -> Option<(Str<64>, f64)>;
} {
    set_calc(c: CalcState);
    add_tape(what: &str, result: f64);
    clear_tape();
});

/// The parts of the player that are tasks of their own on the device.
pub struct Jukebox {
    pub reader: Reader<'static, Raw>,
    engine: Pin<Box<dyn Future<Output = ()>>>,
    speaker: Speaker<'static, Raw>,
    rate: u32,
    /// Until when sound was taken out, in milliseconds.
    played: u64,
    /// What plays it, if it is to be heard.
    loud: Option<Option<Child>>,
    /// The loudest sample since somebody asked.
    pub peak: i32,
}

/// Steps with the card in one go: more than a real card has time for, but the
/// time here comes in pieces of a tenth of a second.
const STEPS: usize = 60;

impl Jukebox {
    /// The player over this invented data.
    #[must_use]
    pub fn new(fake: Fake) -> (Invented, Self) {
        // For as long as the program runs, as in a `static`.
        let stream = vec![0; STREAM].leak();
        let frames = (0..FRAMES).map(|_| AtomicU32::new(0)).collect::<Vec<_>>().leak();
        let deck: &'static Deck<'static, Raw> = Box::leak(Box::new(Deck::new(Memory { stream, frames })));
        let mut engine = deck.engine(vec![0; ARENA].leak(), Box::leak(Box::default()));
        let own = Self {
            reader: deck.reader(Box::leak(Box::<Shelf>::default())),
            engine: Box::pin(async move {
                engine.run().await;
            }),
            speaker: deck.speaker(),
            rate: 44_100,
            played: 0,
            loud: None,
            peak: 0,
        };
        (Invented { fake, music: deck.music() }, own)
    }

    /// The sound is to be heard from here on.
    pub fn listen(&mut self) {
        self.loud = Some(None);
    }

    /// Lets the player work until `ms`. True if the screens have something new.
    pub fn run(&mut self, sys: &mut Invented, card: Option<&mut Volume<'static, Card>>, ms: u64) -> bool {
        sys.music.set_volume(sys.fake.level(Level::Volume).clamp(0, 100) as u8);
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
        news || (second && sys.music.track().is_some_and(|t| !t.paused))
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
