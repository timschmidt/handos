//! What is kept over a restart: how far the last start came, and where it
//! ended if that was a crash. All but a loss of power leaves this memory
//! alone. A crash that also takes the USB line down would leave no trace
//! otherwise.
//!
//! Only the place, never the message: it can quote what the owner has written.
//! The place is a list of addresses, the calls that led there. The names of
//! files and lines are not in the firmware, they took 200 KB of it;
//! `tools/where.py` finds them.
use crate::{memory, parts, update};
use core::{
    arch::asm,
    cell::Cell,
    fmt::Write,
    hint::black_box,
    sync::atomic::{AtomicU32, Ordering},
};
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs};
use hand_trial::fall::{self, STEPS, Way};
use hand_ui::Str;

const FULL: u32 = 0x6c61_7374;
const WORDS: usize = 16;

/// A mark, the length and the text.
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut LAST: [u32; WORDS + 2] = [0; WORDS + 2];

/// Another mark, as the next firmware may have these variables elsewhere.
const FALL: u32 = 0x6661_6c6c;

/// Where it ended: a mark and the addresses, see [`fall::trace`].
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut WAY: [u32; 1 + STEPS] = [0; 1 + STEPS];

/// How far a start came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Step {
    Begun = 1,
    /// Flash and PSRAM are there.
    Memory,
    /// Core 1 runs, and the charger's limits are set or it does not answer.
    Guarded,
    /// The services and the screens are built.
    Built,
    /// All parts were started.
    Running,
    /// [`crate::trial::get_well`]
    Well,
    /// Somebody wanted the restart.
    Wanted,
}

/// A mark, the step, the parts and how many seconds it ran.
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut START: [u32; 4] = [0; 4];

fn get(i: usize) -> u32 {
    // SAFETY: inside; plain words, each written by one store.
    unsafe { (&raw const START).cast::<u32>().add(i % 4).read_volatile() }
}

fn set(i: usize, to: u32) {
    // SAFETY: as in `get`.
    unsafe { (&raw mut START).cast::<u32>().add(i % 4).write_volatile(to) };
}

/// What the start before this one left.
#[derive(Clone, Copy, Debug)]
#[expect(dead_code, reason = "printed")]
struct Before {
    step: Option<Step>,
    parts: u32,
    secs: u32,
}
static BEFORE: Mutex<Cs, Cell<Option<Before>>> = Mutex::new(Cell::new(None));
static WAY_BEFORE: Mutex<Cs, Cell<[u32; STEPS]>> = Mutex::new(Cell::new([0; STEPS]));
static WORDS_BEFORE: Mutex<Cs, Cell<Option<Str<{ WORDS * 4 }>>>> = Mutex::new(Cell::new(None));

/// When each step was reached first, in milliseconds since the chip's timer
/// began.
static AT: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];

pub fn reached(step: Step) {
    let now = embassy_time::Instant::now().as_millis() as u32;
    _ = AT[step as usize & 7].compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
    set(1, step as u32);
    set(2, parts::on());
}

/// Now and then, to know later how long it went well.
pub fn lives(secs: u32) {
    set(3, secs);
}

pub fn on_purpose() {
    reached(Step::Wanted);
}

/// For somebody who connects later: the first lines are lost if nobody
/// listens.
pub fn story() {
    println!("hand_boot reset={:?}", esp_hal::system::reset_reason());
    println!("hand_boot before={:?}", BEFORE.lock(Cell::get));
    let at = |s: Step| AT[s as usize].load(Ordering::Relaxed);
    let steps = [Step::Begun, Step::Memory, Step::Guarded, Step::Built, Step::Running];
    println!("hand_boot steps_ms={:?}", steps.map(at));
    if let Some(words) = WORDS_BEFORE.lock(Cell::get) {
        println!("hand_boot last_words={words:?}");
        let way = way();
        if way[0] != 0 {
            println!("hand_boot fell: {words} at {}", Way(&way));
        }
    }
}

/// In which firmware the last start panicked, or why the watchdog ended it.
/// Never what the program said there, see above.
pub fn words() -> Str<{ WORDS * 4 }> {
    WORDS_BEFORE.lock(Cell::get).unwrap_or_default()
}

/// Where that was, the last call first. Zeros stand for none.
pub fn way() -> [u32; STEPS] {
    WAY_BEFORE.lock(Cell::get)
}

/// The beginning of the name that the linker gives to this image, a hash of
/// all of it. `tools/where.py` knows by it whether it has the right file.
fn image() -> u32 {
    unsafe extern "C" {
        /// See image.x.
        static _image_name: u32;
    }
    // SAFETY: it lies in flash for as long as the firmware runs.
    unsafe { (&raw const _image_name).read_volatile() }.swap_bytes()
}

struct Cut(Str<{ WORDS * 4 }>);

impl Write for Cut {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        s.chars().try_for_each(|c| self.0.write_char(c))
    }
}

/// Calls inside each other: eight fill all windows of registers that the
/// processor has. So it writes those of everybody before to the stack.
#[inline(never)]
fn press_out(calls: u32) -> u32 {
    if calls == 0 { 0 } else { black_box(press_out(black_box(calls - 1))).wrapping_add(1) }
}

/// For the panic handler, before anything that can fail.
#[inline(never)]
pub fn keep() {
    keep_words(fallen());
    let to = (&raw mut WAY).cast::<u32>();
    // SAFETY: only the end of a start and the next one use it.
    unsafe { (&raw mut WAY).write([0; 1 + STEPS]) };
    // SAFETY: as above.
    unsafe { to.write_volatile(FALL) };
    press_out(9);
    let (back, sp): (u32, u32);
    // SAFETY: only reads two registers: where this function returns to, and
    // its stack pointer.
    unsafe { asm!("mov {}, a0", "mov {}, a1", out(reg) back, out(reg) sp, options(nomem, nostack, preserves_flags)) };
    let mut n = 0;
    // Each at once, should the next step fail after all.
    fall::trace(memory::word, back, sp, |at| {
        // SAFETY: as above, and `n` is below `STEPS`.
        unsafe { to.add(1 + n).write_volatile(at) };
        n += 1;
        n < STEPS
    });
}

/// For the console, after [`keep`].
pub fn tell() {
    // SAFETY: nobody writes it any more.
    let [_, way @ ..] = unsafe { (&raw const WAY).read() };
    println!("hand_panic fell: {} at {}", fallen().0, Way(&way));
}

fn fallen() -> Cut {
    let mut text = Cut(Str::new());
    let _ = write!(text, "panic in build {}, image {:08x}", update::BUILD, image());
    text
}

/// Before the watchdog ends it all.
pub fn keep_reason(why: &'static str) {
    let mut text = Cut(Str::new());
    let _ = text.write_str(why);
    keep_words(text);
}

/// It went on after all.
pub fn forget_reason() {
    // SAFETY: as in `keep_words`.
    unsafe { (&raw mut LAST).write([0; WORDS + 2]) };
}

fn keep_words(text: Cut) {
    let mut all = [0; WORDS + 2];
    all[0] = FULL;
    all[1] = text.0.len() as u32;
    for (to, b) in all[2..].iter_mut().zip(text.0.as_bytes().chunks(4)) {
        let mut w = [0; 4];
        w[..b.len()].copy_from_slice(b);
        *to = u32::from_le_bytes(w);
    }
    // SAFETY: only the end of a start and the next one use it.
    unsafe { (&raw mut LAST).write(all) };
}

/// Once, before core 1 runs.
pub fn start() {
    if get(0) == FULL {
        use Step::*;
        let step = [Begun, Memory, Guarded, Built, Running, Well, Wanted].into_iter().find(|s| *s as u32 == get(1));
        BEFORE.lock(|b| b.set(Some(Before { step, parts: get(2), secs: get(3) })));
    }
    set(0, FULL);
    lives(0);
    reached(Step::Begun);
    learn_words();
    story();
}

fn learn_words() {
    // SAFETY: there is only this thread yet.
    let [mark, way @ ..] = unsafe { (&raw mut WAY).replace([0; 1 + STEPS]) };
    if mark == FALL {
        WAY_BEFORE.lock(|w| w.set(way));
    }
    // SAFETY: there is only this thread yet.
    let all = unsafe { (&raw mut LAST).replace([0; WORDS + 2]) };
    if all[0] != FULL {
        return;
    }
    let mut bytes = [0; WORDS * 4];
    bytes.as_chunks_mut::<4>().0.iter_mut().zip(&all[2..]).for_each(|(to, w)| *to = w.to_le_bytes());
    let text = bytes.get(..all[1] as usize).and_then(|b| core::str::from_utf8(b).ok());
    WORDS_BEFORE.lock(|w| w.set(Some(text.unwrap_or("unreadable").into())));
}
