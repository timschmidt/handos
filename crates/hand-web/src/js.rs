//! What the page calls. One thread, one device; numbers and bytes only, so
//! that `site/try/try.js` stays readable.

use crate::device::{Device, Saved, Wish};
use core::cell::RefCell;
use embassy_time_driver::Driver;
use hand_sim::machine::RANDOM;
use hand_ui::{Key, Point};
use std::task::Waker;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = performance, js_name = now)]
    fn clock() -> f64;
    #[wasm_bindgen(js_namespace = crypto, js_name = getRandomValues, catch)]
    fn random_values(out: &mut [u8]) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn complain(text: &str);
}

/// The time for `embassy-time`. Nobody has to be woken: everything is asked
/// with each picture whether it goes on.
struct Clock;

impl Driver for Clock {
    fn now(&self) -> u64 {
        (clock() * (embassy_time_driver::TICK_HZ as f64 / 1000.)) as u64
    }
    fn schedule_wake(&self, _: u64, waker: &Waker) {
        waker.wake_by_ref();
    }
}

embassy_time_driver::time_driver_impl!(static CLOCK: Clock = Clock);

fn random(out: &mut [u8]) {
    // A browser gives at most so many at once.
    for part in out.chunks_mut(65_536) {
        if random_values(part).is_err() {
            // Keys and codes must never be made of anything else.
            panic!("no random numbers from the browser");
        }
    }
}

#[derive(Default)]
struct Page {
    saved: Saved,
    device: Option<Device>,
    picture: Vec<u8>,
}

thread_local!(static PAGE: RefCell<Page> = RefCell::default());

fn with<T: Default>(f: impl FnOnce(&mut Device) -> T) -> T {
    PAGE.with_borrow_mut(|p| p.device.as_mut().map(f).unwrap_or_default())
}

#[wasm_bindgen(start)]
fn begin() {
    std::panic::set_hook(Box::new(|p| complain(&p.to_string())));
    _ = RANDOM.set(random);
}

/// A piece of 4 KB that was kept, before [`start`].
#[wasm_bindgen]
pub fn restore(part: usize, piece: u32, bytes: &[u8]) -> bool {
    PAGE.with_borrow_mut(|p| p.saved.put(part, piece, bytes))
}

/// Switches the device on. An empty text, or what is wrong.
#[wasm_bindgen]
pub fn start(ms: f64, unix: f64, zone: &str) -> String {
    PAGE.with_borrow_mut(|p| match Device::start(std::mem::take(&mut p.saved), ms as u64, unix as i64, zone) {
        Ok(d) => {
            p.device = Some(d);
            p.picture = vec![0; 240 * 320 * 4];
            String::new()
        }
        Err(e) => e,
    })
}

/// Goes on until this time. 1: there is another picture, 2: start anew, 4: it
/// is off, 8: another Rune is needed.
#[wasm_bindgen]
pub fn run(ms: f64) -> u32 {
    PAGE.with_borrow_mut(|p| {
        let Some(d) = &mut p.device else { return 0 };
        let news = d.run(ms as u64);
        if news {
            d.paint(&mut p.picture);
        }
        let wish = match d.take_wish() {
            None => 0,
            Some(Wish::Restart) => 2,
            Some(Wish::Off) => 4,
            Some(Wish::Rune) => 8,
        };
        u32::from(news) | wish
    })
}

/// Whether old pictures shine through for a while, as on the panel.
#[wasm_bindgen]
pub fn ghosts(on: bool) {
    with(|d| d.set_ghosts(on));
}

/// Where the picture lies: 240 by 320 pixels of four bytes.
#[wasm_bindgen]
pub fn picture() -> *const u8 {
    PAGE.with_borrow(|p| p.picture.as_ptr())
}

/// The name of a key cap, as in the scripts of the simulator.
#[wasm_bindgen]
pub fn key(ms: f64, name: &str, down: bool) {
    if let Some(k) = hand_sim::script::switch(name) {
        with(|d| d.key(ms as u64, k, down));
    }
}

/// Keys that the device reaches in two steps, by the names of the browser, and
/// signs that are typed as they are.
#[wasm_bindgen]
pub fn press(ms: f64, name: &str) {
    let mut letters = name.chars();
    let k = match (name, letters.next(), letters.next()) {
        ("ArrowUp", ..) => Key::Up,
        ("ArrowDown", ..) => Key::Down,
        ("ArrowLeft", ..) => Key::Left,
        ("ArrowRight", ..) => Key::Right,
        ("PageUp", ..) => Key::PageUp,
        ("PageDown", ..) => Key::PageDown,
        ("Home", ..) => Key::LineStart,
        ("End", ..) => Key::LineEnd,
        ("Delete", ..) => Key::Delete,
        (_, Some(c), None) if !c.is_control() => Key::Char(c),
        _ => return,
    };
    with(|d| d.press(ms as u64, k));
}

/// Places of the fingers on the screen, x and y in turn. None: all are lifted.
#[wasm_bindgen]
pub fn fingers(ms: f64, places: &[i32]) {
    let all = places.as_chunks::<2>().0.iter().take(2);
    let all = all.map(|[x, y]| Point::new((*x).clamp(0, 239), (*y).clamp(0, 319))).collect();
    with(|d| d.fingers(ms as u64, all));
}

/// The wheel was turned with the pointer at this place: so many pixels of the
/// device to the right and down.
#[wasm_bindgen]
pub fn wheel(ms: f64, x: i32, y: i32, right: f64, down: f64) {
    with(|d| d.wheel(ms as u64, Point::new(x.clamp(0, 239), y.clamp(0, 319)), right, down));
}

/// The page was away for so many seconds more than its clock has counted.
#[wasm_bindgen]
pub fn slept(seconds: f64) {
    with(|d| d.slept(seconds as i64));
}

/// What the screen reader says, if it is something new.
#[wasm_bindgen]
pub fn said() -> Option<String> {
    with(Device::take_said)
}

/// The sound since the last call, left and right in turn. The first number is
/// how many pairs make a second.
#[wasm_bindgen]
pub fn sound() -> Vec<i32> {
    with(|d| {
        d.take_sound().map_or_else(Vec::new, |s| {
            [s.rate.cast_signed()].into_iter().chain(s.samples.iter().map(|v| i32::from(*v))).collect()
        })
    })
}

/// What has changed since the last call, to be kept all together or not at
/// all: for each piece its part, its number (both four bytes, the lower first)
/// and its 4096 bytes.
#[wasm_bindgen]
pub fn changes() -> Vec<u8> {
    with(|d| {
        let mut out = Vec::new();
        for (part, piece, bytes) in d.take_changes() {
            out.extend((part as u32).to_le_bytes());
            out.extend(piece.to_le_bytes());
            out.extend(bytes);
        }
        out
    })
}

/// The page may be gone in a moment: [`changes`] has everything after this.
#[wasm_bindgen]
pub fn hurry() {
    with(Device::hurry);
}

/// Rune is run by the page from here on. An empty text, or what is wrong.
#[wasm_bindgen]
pub fn use_rune(there: bool) -> String {
    with(|d| if there { d.use_rune() } else { d.lack_rune() }.err().unwrap_or_default())
}

/// The next message for Rune: its kind in two bytes, then its bytes.
#[wasm_bindgen]
pub fn rune_frame() -> Option<Vec<u8>> {
    with(Device::rune_frame).map(|(kind, bytes)| [&kind.to_le_bytes(), &bytes[..]].concat())
}

/// The same from Rune.
#[wasm_bindgen]
pub fn rune_says(frame: &[u8]) {
    if let Some((kind, bytes)) = frame.split_first_chunk() {
        with(|d| d.rune_says((u16::from_le_bytes(*kind), bytes.to_vec())));
    }
}

/// Rune's worker is at its end.
#[wasm_bindgen]
pub fn rune_ended() {
    with(Device::rune_ended);
}

/// Puts a file on the card. False if there is no room.
#[wasm_bindgen]
pub fn put_file(path: &str, bytes: &[u8]) -> bool {
    with(|d| d.put_file(path, bytes))
}

#[wasm_bindgen]
pub fn file(path: &str) -> Option<Vec<u8>> {
    with(|d| d.file(path))
}

/// All files on the card, each as its length, a tab and its path.
#[wasm_bindgen]
pub fn files() -> Vec<String> {
    with(|d| d.files().into_iter().map(|(path, len)| format!("{len}\t{path}")).collect())
}

// -- for the tests of the page --

#[wasm_bindgen]
pub fn screen() -> String {
    with(|d| d.screen())
}

/// No ghosts any more, and black as deep as it gets.
#[wasm_bindgen]
pub fn clean() {
    with(Device::clean);
}

#[wasm_bindgen]
pub fn is_calm() -> bool {
    with(|d| d.is_calm())
}

#[wasm_bindgen]
pub fn has_heard_all() -> bool {
    with(|d| d.has_heard_all())
}

/// Commands of the simulator's scripts, at once: they overtake keys that wait.
/// An empty text, or what is wrong.
#[wasm_bindgen]
pub fn script(text: &str) -> String {
    with(|d| hand_sim::script::run(d.sim(), text, 1).err().unwrap_or_default())
}
