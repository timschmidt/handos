//! `81-pin`: opens the device, the vault and private notes; and the pages
//! on which the lock is set up, with its recovery code.

use super::Id;
use super::parts::{Face, pad_key, pad_place};
use crate::screen::{Cx, Message, Nav, Notice, Screen};
use crate::services::{Check, ERASE_AFTER, LONGEST_CODE, Lock, LockStyle, Pref, Tries};
use hand_ui::font::{HEAD, SMALL, TERM6, UI, UI_BOLD};
use hand_ui::{BAR_TOP, Button, CONTENT, Edit, Ink, Key, Mode, Rect, Str, TextBuf, Ui, icons, text};

/// Arguments of [`Id::Pin`] and [`Id::Recover`].
pub mod what {
    pub const DEVICE: u32 = 0;
    pub const VAULT: u32 = 1;
    pub const NOTES: u32 = 2;
    /// Ask before the security page opens.
    pub const SECURITY: u32 = 4;
    /// The code of a backup, and with it the place of that one in the list: for
    /// [`Id::Recover`](super::Id::Recover) alone.
    pub const BACKUP: u32 = 0x100;
}

const LONGEST: usize = 10;
const SHORTEST: usize = 4;

/// A code that is being typed. Wiped when it goes.
#[derive(Default)]
struct Typed {
    text: Str<LONGEST_CODE>,
    edit: Edit,
}

impl Typed {
    fn clear(&mut self) {
        self.text.wipe();
        self.edit = Edit::default();
    }
}

impl Drop for Typed {
    fn drop(&mut self) {
        self.text.wipe();
    }
}

#[derive(Eq, PartialEq)]
enum Act {
    None,
    Accept,
    Leave,
    /// To the recovery code.
    Recover,
}

/// What stands around the place where a code is typed.
struct Around<'a> {
    head: &'a str,
    line: &'a str,
    /// The word on the button.
    word: &'a str,
    /// Why it cannot be used now.
    off: Option<&'a str>,
    /// Whether the way out for somebody who forgot the code is offered.
    recover: bool,
}

/// A page that asks for a code: the pad for a PIN, a field for a passphrase.
/// While a program from someone else is still ending, it takes none.
fn ask(ui: &mut Ui<'_>, cx: &Cx<'_>, style: LockStyle, t: &mut Typed, a: &Around<'_>) -> Act {
    let held = cx.sys.stranger_runs();
    let wait = Around { line: cx.s.one_moment, off: Some(cx.s.one_moment), ..*a };
    let act = ask_for(ui, cx, style, t, if held { &wait } else { a });
    if held {
        t.clear();
    }
    if held && act == Act::Accept { Act::None } else { act }
}

fn ask_for(ui: &mut Ui<'_>, cx: &Cx<'_>, style: LockStyle, t: &mut Typed, a: &Around<'_>) -> Act {
    // No app can draw this line: so the owner knows who asks.
    ui.system_line(false);
    ui.c.image(112, 27, &icons::LOCK, Ink::Black);
    ui.c.text_centre(120, 48, a.head, &HEAD, Ink::Black);
    let mut enter = Button::new(a.word).enter();
    if let Some(why) = a.off {
        enter = enter.disabled(why);
    }
    if a.recover && ui.key(Key::Command('R')) {
        return Act::Recover;
    }
    if style == LockStyle::Phrase {
        ui.autofocus().secret_field(Rect::new(8, 70, 224, 26), &mut t.edit, &mut t.text, "");
        ui.c.prose((8, 108), 224, 13, a.line, &SMALL, Ink::Black, 148);
        let leave = ui.button(Rect::new(8, 150, 106, 26), cx.s.cancel);
        if ui.button(Rect::new(126, 150, 106, 26), enter) {
            return Act::Accept;
        }
        if a.recover && ui.button(Rect::new(8, 186, 224, 26), cx.s.recovery_key) {
            return Act::Recover;
        }
        return if leave || ui.key(Key::Backspace) { Act::Leave } else { Act::None };
    }
    ui.set_mode(Mode::Number);
    let count = t.text.len().clamp(6, LONGEST) as i32;
    let x = 120 - (count * 20 - 6) / 2;
    for i in 0..count {
        let r = Rect::new(x + i * 20, 70, 14, 14);
        if i < t.text.len() as i32 {
            ui.c.disc(r, Ink::Black);
        } else {
            ui.c.ring(r, 1, Ink::Black);
        }
    }
    ui.c.label_centre(120, 96, 232, a.line, &SMALL, Ink::Black);
    let mut key = match ui.press().map(|p| p.key) {
        Some(Key::Char(c)) if c.is_ascii_digit() => Some(c),
        Some(Key::Backspace) => Some('<'),
        _ => None,
    };
    if key.is_some() {
        ui.take();
    }
    for (i, c) in "123456789x0<".chars().enumerate() {
        let face = match c {
            'x' => Face::Word(cx.s.cancel),
            '<' => Face::Icon(&icons::ERASE),
            _ => Face::Digit("1234567890".get(if c == '0' { 9..10 } else { i..i + 1 }).unwrap_or("")),
        };
        if pad_key(ui, pad_place(i, 114), &face) {
            key = Some(c);
        }
    }
    // Below the pad, where buttons are: a line of text beside the circles was
    // not taken for something to tap.
    let wide = if a.recover { 62 } else { 216 };
    let accept = ui.autofocus().button(Rect::new(12, 290, wide, 24), enter);
    if a.recover && ui.button(Rect::new(78, 290, 150, 24), cx.s.recovery_key) {
        return Act::Recover;
    }
    match key {
        Some('x') => return Act::Leave,
        Some('<') if t.text.is_empty() => return Act::Leave,
        Some('<') => _ = t.text.splice(t.text.len() - 1..t.text.len(), ""),
        Some(c) if t.text.len() < LONGEST => t.text.push(c),
        Some(_) => {}
        None if accept => return Act::Accept,
        None => {}
    }
    Act::None
}

/// Whether a new code is long enough; says so if not.
fn long_enough(cx: &mut Cx<'_>, style: LockStyle, code: &str) -> bool {
    let short = code.len() < if style == LockStyle::Phrase { 10 } else { SHORTEST };
    if short {
        cx.toast(if style == LockStyle::Phrase { cx.s.phrase_too_short } else { cx.s.pin_too_short });
    }
    !short
}

/// See [`what`] for the argument.
#[derive(Default)]
pub struct Pin {
    what: u32,
    typed: Typed,
    /// What is being compared, before the security page only.
    tried: Typed,
    /// An answer is still to come.
    asked: bool,
}

impl Pin {
    fn accept(&mut self, cx: &mut Cx<'_>) -> Nav {
        let lock = match self.what {
            what::VAULT => Lock::Vault,
            what::NOTES => Lock::Notes,
            _ => Lock::Device,
        };
        if self.typed.text.len() < SHORTEST {
            cx.toast(cx.s.pin_too_short);
            return Nav::Stay;
        }
        cx.sys.try_code(lock, &self.typed.text);
        if self.what == what::SECURITY {
            // It is needed again if it is right: see `answer`.
            self.tried.text = self.typed.text;
        }
        self.typed.clear();
        self.asked = true;
        self.answer(cx)
    }

    fn answer(&mut self, cx: &mut Cx<'_>) -> Nav {
        let check = cx.sys.check();
        if !self.asked || check == Check::Busy {
            return Nav::Stay;
        }
        cx.sys.end_check();
        self.asked = false;
        if check == Check::Right && self.what == what::SECURITY {
            // Whoever is about to change the lock has just typed it.
            cx.sys.hold_code(&self.tried.text);
        }
        self.tried.clear();
        match check {
            Check::Right if self.what == what::SECURITY => Nav::Replace(Id::SettingsPage, super::settings::SECURITY),
            Check::Right => Nav::Back,
            Check::Failed => {
                cx.toast(cx.s.store_bad);
                Nav::Stay
            }
            Check::NoRoom => {
                cx.toast(cx.s.no_room_for_code);
                Nav::Stay
            }
            _ => Nav::Stay,
        }
    }
}

impl Screen for Pin {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.what = arg;
        // Nobody waits for an older answer any more.
        cx.sys.end_check();
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let style = cx.sys.lock_style();
        // Something was locked meanwhile, and with it goes what was typed.
        self.asked &= cx.sys.check() != Check::None;
        if !self.asked {
            self.tried.clear();
        }
        let Tries { wrong, wait } = cx.sys.tries();
        let mut line: Str<64> = Str::new();
        if self.asked {
            line.push_str(s.one_moment);
        } else if wait > 0 {
            line = text!("{} {}", s.try_again_in, crate::strings::span(wait));
            ui.wake_at(ui.now + 1000);
        } else if wrong > 0 {
            line.push_str(if style == LockStyle::Phrase { s.wrong_phrase } else { s.wrong_pin });
        }
        // A number of tries counts down only where something happens at zero.
        if !self.asked && wrong > 0 && wrong < ERASE_AFTER && cx.sys.pref(Pref::EraseVault) != 0 {
            line.push_str(" · ");
            line.push_str(&s.count((ERASE_AFTER - wrong) as usize, s.tries_left));
        }
        // Whoever has forgotten it finds the way out here, and nobody else
        // is bothered with it.
        let recover = wrong > 0 && !self.asked && cx.sys.has_recovery();
        let head = if style == LockStyle::Phrase { s.enter_phrase } else { s.enter_pin };
        let off = (self.asked || wait > 0).then_some(line.as_str());
        let around = Around { head, line: &line, word: s.unlock_word, off, recover };
        match ask(ui, cx, style, &mut self.typed, &around) {
            Act::None => Nav::Stay,
            Act::Recover => Nav::Go(Id::Recover, self.what),
            Act::Accept => self.accept(cx),
            // Behind the PIN of the device lies the lock screen, not the app.
            Act::Leave if self.what == what::DEVICE => Nav::Replace(Id::Lock, 0),
            Act::Leave => Nav::Back,
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m != Message::Notice(Notice::Changed) {
            return Nav::Stay;
        }
        // Back from the recovery code, which has opened everything.
        let lock = match self.what {
            what::VAULT => Lock::Vault,
            what::NOTES => Lock::Notes,
            _ => return self.answer(cx),
        };
        if cx.sys.is_open(lock) && !self.asked { Nav::Back } else { self.answer(cx) }
    }

    fn is_alone(&self) -> bool {
        self.what == what::DEVICE
    }
}

/// How long one core of an ordinary PC needs for all PINs of 4 to 8 digits
/// once it has a copy of the flash, from `hand-vault`'s THREATS.md.
fn worth(cx: &Cx<'_>, digits: usize) -> Str<64> {
    let s = cx.s;
    match digits.checked_sub(SHORTEST) {
        None => Str::new(),
        Some(i) => text!("{digits} {}", s.pin_worth.get(i).copied().unwrap_or(s.pin_worth[4])),
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Step {
    #[default]
    Choose,
    /// The present code.
    Old,
    New,
    /// A new code is typed twice: nobody sees it, and a slip would lock its
    /// owner out.
    Again,
    /// A recovery code or none: only then is anything stored.
    Offer,
    /// The device works on it.
    Work,
}

/// Which lock the device has: what each kind is worth, then the code.
#[derive(Default)]
pub struct LockSetup {
    step: Step,
    /// The step that has the focus.
    drawn: Step,
    style: LockStyle,
    /// The passphrase that was made here, to be typed off the screen.
    made: Typed,
    old: Typed,
    new: Typed,
    again: Typed,
    /// Only the present code is missing.
    ready: bool,
    /// The new code waits for a recovery code on paper.
    paper: bool,
}

/// Words of a passphrase that withstands whoever has a copy of the flash.
const WORDS: u8 = 6;

impl LockSetup {
    fn make(&mut self, cx: &mut Cx<'_>) {
        let words =
            crate::services::Recipe { words: true, length: WORDS, capitals: false, digits: false, signs: false };
        let mut phrase = cx.sys.make_password(&words);
        self.made.text = phrase.as_str().into();
        phrase.wipe();
    }

    fn picked(&mut self, cx: &mut Cx<'_>, style: LockStyle) -> Nav {
        (self.style, self.ready, self.paper) = (style, false, false);
        if cx.sys.lock_style() == LockStyle::Off {
            return if style == LockStyle::Off { Nav::Back } else { self.ask_new(cx) };
        }
        if cx.sys.holds_code() {
            return self.ask_new(cx);
        }
        self.step = Step::Old;
        Nav::Stay
    }

    fn ask_new(&mut self, cx: &mut Cx<'_>) -> Nav {
        if self.style == LockStyle::Off {
            return self.set(cx);
        }
        self.step = Step::New;
        if self.style == LockStyle::Phrase {
            self.make(cx);
        }
        Nav::Stay
    }

    /// The new code is known. Without a recovery code there is a question
    /// first, and nothing counts before its answer.
    fn typed(&mut self, cx: &mut Cx<'_>) -> Nav {
        if cx.sys.has_recovery() {
            return self.set(cx);
        }
        self.step = Step::Offer;
        Nav::Stay
    }

    fn set(&mut self, cx: &mut Cx<'_>) -> Nav {
        self.ready = true;
        if self.old.text.is_empty() && cx.sys.lock_style() != LockStyle::Off && !cx.sys.holds_code() {
            // Too long ago after all, or something was locked meanwhile.
            self.step = Step::Old;
            return Nav::Stay;
        }
        self.step = Step::Work;
        cx.sys.set_code(&self.old.text, self.style, &self.new.text, self.paper);
        self.answer(cx)
    }

    fn answer(&mut self, cx: &mut Cx<'_>) -> Nav {
        let check = cx.sys.check();
        if self.step != Step::Work || check == Check::Busy {
            return Nav::Stay;
        }
        cx.sys.end_check();
        match check {
            // As at the first start: it counts with the end of its recovery
            // code.
            Check::Right if self.paper => {
                self.paper = false;
                return Nav::Replace(Id::Recovery, NEW);
            }
            Check::Right => {
                cx.toast(cx.s.lock_stored);
                return Nav::Back;
            }
            Check::Failed | Check::NoRoom => {
                cx.toast(if check == Check::Failed { cx.s.store_bad } else { cx.s.no_room_for_code });
                self.step = Step::Choose;
            }
            _ => {
                // Before anything new was thought of, had it been compared
                // then; but each try costs a second and counts.
                self.old.clear();
                self.step = Step::Old;
                cx.toast(cx.s.wrong_old);
            }
        }
        Nav::Stay
    }

    fn choose(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.lock_title);
        let now = cx.sys.lock_style();
        let mut y = CONTENT.y + 5;
        for (style, (name, why)) in [LockStyle::Pin, LockStyle::Phrase, LockStyle::Off].into_iter().zip(&s.lock_kinds) {
            let lines = SMALL.lines(why, 208).count() as i32;
            let r = Rect::new(6, y, 228, 26 + 13 * lines);
            // Whoever has no lock comes for one.
            if style == if now == LockStyle::Off { LockStyle::Pin } else { now } {
                ui.autofocus();
            }
            let hit = ui.target_in(r, r);
            let (ink, paper) = if hit.lit { (Ink::White, Ink::Black) } else { (Ink::Black, Ink::White) };
            ui.c.card(r, 4, 1, Ink::Black, paper);
            ui.c.label(r.x + 9, y + 7, 232 - (r.x + 9), name, &UI_BOLD, ink);
            if style == now {
                ui.c.image(r.right() - 22, y + 6, &icons::TICK, ink);
            }
            ui.c.prose((r.x + 9, y + 22), 208, 13, why, &SMALL, ink, y + r.h - 3);
            y += r.h + 5;
            if hit.clicked {
                return self.picked(cx, style);
            }
        }
        ui.c.prose((8, y + 3), 224, 13, s.never_sealed, &SMALL, Ink::Black, BAR_TOP - 3);
        let mut bar = ui.bar();
        if now != LockStyle::Off && bar.right(s.recovery_word) {
            return Nav::Go(Id::Recovery, 1);
        }
        Nav::Stay
    }

    /// The passphrase that was made is on the screen until it was typed
    /// once.
    fn phrase(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.lock_kinds[1].0);
        let own = self.made.text.is_empty();
        let y = ui.c.prose(
            (8, CONTENT.y + 10),
            224,
            16,
            if own { s.phrase_own } else { s.phrase_made },
            &UI,
            Ink::Black,
            if own { 180 } else { 140 },
        );
        let mut top = y + 6;
        if !own {
            let r = Rect::new(8, top, 224, 58);
            ui.c.frame(r, 1, Ink::Black);
            for (i, word) in self.made.text.split(' ').enumerate() {
                let (x, y) = (r.x + 12 + i as i32 % 3 * 70, r.y + 14 + i as i32 / 3 * 22);
                ui.c.secret(x, y, word, &UI_BOLD, Ink::Black);
            }
            top += 68;
        }
        ui.autofocus().secret_field(Rect::new(8, top, 224, 26), &mut self.new.edit, &mut self.new.text, "");
        let mut bar = ui.bar();
        let next = bar.left(Button::new(s.next).enter());
        if !own && bar.left(s.other_words) {
            self.make(cx);
            self.new.clear();
        }
        if bar.right(if own { s.words_made_here } else { s.my_own }) {
            self.new.clear();
            if own { self.make(cx) } else { self.made.clear() }
        }
        if next && !own && self.new.text != self.made.text {
            cx.toast(s.pin_differs);
        } else if next && long_enough(cx, self.style, &self.new.text) {
            if !own {
                return self.typed(cx);
            }
            self.step = Step::Again;
        }
        Nav::Stay
    }

    fn again(&mut self, cx: &mut Cx<'_>) -> Nav {
        if self.new.text == self.again.text {
            return self.typed(cx);
        }
        cx.toast(cx.s.pin_differs);
        self.new.clear();
        self.again.clear();
        self.step = Step::New;
        Nav::Stay
    }
}

impl Screen for LockSetup {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        cx.sys.end_check();
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        if core::mem::replace(&mut self.drawn, self.step) != self.step {
            ui.refocus();
        }
        let phrase = self.style == LockStyle::Phrase;
        let around = |head, line, word| Around { head, line, word, off: None, recover: false };
        let act = match self.step {
            Step::Choose => return self.choose(ui, cx),
            Step::New if phrase => return self.phrase(ui, cx),
            Step::Old => {
                let now = cx.sys.lock_style();
                let head = if now == LockStyle::Phrase { s.present_phrase } else { s.present_pin };
                ask(ui, cx, now, &mut self.old, &around(head, "", s.next))
            }
            Step::New => {
                let line = worth(cx, self.new.text.len());
                ask(ui, cx, self.style, &mut self.new, &around(s.new_pin, &line, s.next))
            }
            Step::Again => {
                let head = if phrase { s.new_phrase } else { s.new_pin };
                ask(ui, cx, self.style, &mut self.again, &around(head, s.pin_again, s.done))
            }
            Step::Work => {
                ui.title_back(s.lock_title);
                ui.c.label_centre(120, 140, 232, s.one_moment, &UI, Ink::Black);
                return Nav::Stay;
            }
            Step::Offer => {
                ui.title_back(s.recovery_word);
                ui.c.prose((8, CONTENT.y + 12), 224, 16, s.recovery_why, &UI, Ink::Black, BAR_TOP - 3);
                let mut bar = ui.bar();
                let make = bar.left(Button::new(s.make_one).enter());
                if !make && !bar.right(s.without_it) {
                    return Nav::Stay;
                }
                self.paper = make;
                return self.set(cx);
            }
        };
        match (act, self.step) {
            (Act::None | Act::Recover, _) => Nav::Stay,
            (Act::Leave, _) => {
                *self = Self { drawn: self.drawn, ..Self::default() };
                Nav::Stay
            }
            (_, Step::Old) if self.ready => self.set(cx),
            (_, Step::Old) => self.ask_new(cx),
            (_, Step::New) => {
                if long_enough(cx, self.style, &self.new.text) {
                    self.step = Step::Again;
                }
                Nav::Stay
            }
            _ => self.again(cx),
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Notice(Notice::Changed) { self.answer(cx) } else { Nav::Stay }
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        // Whoever has typed a new code twice must not believe that it counts.
        if self.step == Step::Offer || (self.step == Step::Work && self.paper) {
            cx.toast(cx.s.lock_as_before);
        }
    }
}

/// Argument of [`Id::Recovery`] for a new code of the lock that waits for it.
const NEW: u32 = 3;

/// Argument of [`Id::Recovery`] for the first PIN, which does not count before
/// its recovery code: the page stays until the owner has it on paper, or goes
/// back to set none.
pub(super) const FIRST: u32 = 2;

/// Shows the new recovery code. It counts once the owner has typed the end of
/// it. Argument: 1 asks for the present code and makes one first; [`NEW`] or
/// [`FIRST`].
#[derive(Default)]
pub struct Recovery {
    first: bool,
    /// The lock itself changes with it.
    lock: bool,
    ask: bool,
    typed: Typed,
    proof: Str<8>,
    edit: Edit,
}

impl Recovery {
    /// Back to where the first PIN is typed, or left out.
    fn again(cx: &mut Cx<'_>) -> Nav {
        cx.sys.forget_recovery();
        Nav::Replace(Id::Setup, super::system::PIN as u32)
    }
}

impl Screen for Recovery {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        (self.ask, self.first, self.lock) = (arg == 1, arg == FIRST, arg == NEW);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let mut code = cx.sys.recovery();
        let check = cx.sys.check();
        if self.ask {
            let style = cx.sys.lock_style();
            let head = if style == LockStyle::Phrase { s.present_phrase } else { s.present_pin };
            let line = if check == Check::Wrong { s.wrong_old } else { "" };
            match ask(ui, cx, style, &mut self.typed, &Around { head, line, word: s.next, off: None, recover: false }) {
                Act::None | Act::Recover => return Nav::Stay,
                Act::Leave => return Nav::Back,
                Act::Accept => {}
            }
            cx.sys.make_recovery(&self.typed.text);
            self.typed.clear();
            self.ask = cx.sys.check() == Check::Wrong;
            ui.refocus();
            return Nav::Stay;
        }
        if self.first {
            ui.title(s.recovery_word);
        } else {
            ui.title_back(s.recovery_word);
        }
        if code.is_empty() {
            let busy = check == Check::Busy;
            ui.c.label_centre(120, 140, 232, if busy { s.one_moment } else { s.no_recovery }, &UI, Ink::Black);
            if self.first && !busy && ui.bar().left(Button::new(s.back).enter()) {
                return Self::again(cx);
            }
            return Nav::Stay;
        }
        let y = ui.c.prose((8, CONTENT.y + 10), 224, 16, s.recovery_write, &UI, Ink::Black, 140);
        let r = Rect::new(8, y + 6, 224, 76);
        ui.c.frame(r, 1, Ink::Black);
        for (i, group) in code.split('-').enumerate() {
            let (x, y) = (r.x + 16 + i as i32 % 3 * 68, r.y + 12 + i as i32 / 3 * 22);
            ui.c.secret(x, y, group, &HEAD, Ink::Black);
        }
        ui.c.label(8, r.bottom() + 14, 224, s.recovery_proof, &SMALL, Ink::Black);
        ui.autofocus().secret_field(Rect::new(8, r.bottom() + 28, 80, 26), &mut self.edit, &mut self.proof, "");
        let end = code.len().checked_sub(4).and_then(|n| code.get(n..)).unwrap_or("");
        let right = end.eq_ignore_ascii_case(self.proof.trim());
        code.wipe();
        let mut bar = ui.bar();
        if self.first && bar.left(s.back) {
            return Self::again(cx);
        }
        let done = bar.right(Button::new(s.done).enter());
        if !done {
            return Nav::Stay;
        }
        if !right {
            cx.toast(s.other_key);
        } else if !cx.sys.confirm_recovery() {
            cx.toast(s.store_bad);
        } else {
            if self.lock {
                cx.toast(s.lock_stored);
            }
            return if self.first { Nav::Replace(Id::Launcher, 0) } else { Nav::Back };
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Notice(Notice::Changed) && cx.sys.check() == Check::Wrong {
            self.ask = true;
        }
        Nav::Stay
    }

    fn is_alone(&self) -> bool {
        self.first
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        // After an alarm, or a rest, the first one is shown again.
        if self.first {
            return;
        }
        cx.sys.end_check();
        if !cx.sys.recovery().is_empty() {
            cx.toast(if self.lock { cx.s.lock_as_before } else { cx.s.recovery_dropped });
        }
        cx.sys.forget_recovery();
    }
}

/// The PIN is forgotten: the recovery code opens, and a new PIN is set.
/// Argument: see [`what`].
#[derive(Default)]
pub struct Recover {
    what: u32,
    step: Step,
    drawn: Step,
    written: Typed,
    new: Typed,
    again: Typed,
}

impl Recover {
    /// Both codes are there: the one of the backup, and the present one.
    fn open_backup(&mut self, cx: &mut Cx<'_>, i: u32) -> Nav {
        self.step = Step::Work;
        cx.sys.open_backup(i as usize, &self.new.text, &self.written.text);
        self.new.clear();
        self.answer(cx)
    }

    fn answer(&mut self, cx: &mut Cx<'_>) -> Nav {
        let check = cx.sys.check();
        if self.step != Step::Work || check == Check::Busy {
            return Nav::Stay;
        }
        cx.sys.end_check();
        if check == Check::Right {
            if self.what >= what::BACKUP {
                return Nav::Back;
            }
            cx.toast(cx.s.lock_stored);
            // The page that asked for the PIN is not needed any more.
            return if self.what == what::DEVICE { Nav::Home } else { Nav::Back };
        }
        cx.toast(match check {
            Check::Failed => cx.s.store_bad,
            Check::NoRoom => cx.s.no_room_for_code,
            // Two codes were typed, and only a wrong PIN is counted.
            _ if self.what >= what::BACKUP && cx.sys.tries().wrong > 0 => cx.s.wrong_old,
            _ => cx.s.wrong_recovery,
        });
        self.step = Step::Choose;
        Nav::Stay
    }
}

impl Screen for Recover {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.what = arg;
        cx.sys.end_check();
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let style = cx.sys.lock_style();
        let phrase = style == LockStyle::Phrase;
        if core::mem::replace(&mut self.drawn, self.step) != self.step {
            ui.refocus();
        }
        let head = if phrase { s.new_phrase } else { s.new_pin };
        let of_backup = self.what.checked_sub(what::BACKUP);
        match self.step {
            Step::Old => {
                let head = if phrase { s.present_phrase } else { s.present_pin };
                let around = Around { head, line: "", word: s.next, off: None, recover: false };
                match ask(ui, cx, style, &mut self.new, &around) {
                    Act::Accept => return self.open_backup(cx, of_backup.unwrap_or(0)),
                    Act::Leave => self.step = Step::Choose,
                    _ => {}
                }
            }
            Step::New => {
                let line = if phrase { s.phrase_own.into() } else { worth(cx, self.new.text.len()) };
                let around = Around { head, line: &line, word: s.next, off: None, recover: false };
                match ask(ui, cx, style, &mut self.new, &around) {
                    Act::Accept if long_enough(cx, style, &self.new.text) => self.step = Step::Again,
                    Act::Leave => self.step = Step::Choose,
                    _ => {}
                }
            }
            Step::Again => {
                match ask(
                    ui,
                    cx,
                    style,
                    &mut self.again,
                    &Around { head, line: s.pin_again, word: s.done, off: None, recover: false },
                ) {
                    Act::Accept if self.again.text == self.new.text => {
                        self.step = Step::Work;
                        cx.sys.recover(&self.written.text, style, &self.new.text);
                        self.new.clear();
                        self.again.clear();
                        return self.answer(cx);
                    }
                    Act::None => {}
                    act => {
                        if act == Act::Accept {
                            cx.toast(s.pin_differs);
                        }
                        self.new.clear();
                        self.again.clear();
                        self.step = Step::New;
                    }
                }
            }
            Step::Work => ui.c.label_centre(120, 140, 232, s.one_moment, &UI, Ink::Black),
            _ => {
                ui.c.image(112, 16, &icons::LOCK, Ink::Black);
                ui.c.text_centre(120, 42, s.recovery_word, &HEAD, Ink::Black);
                let words = if of_backup.is_some() { s.backup_type_code } else { s.recovery_type };
                let y = ui.c.prose((8, 66), 224, 16, words, &UI, Ink::Black, 118);
                ui.autofocus().secret_field(
                    Rect::new(8, y + 6, 224, 26),
                    &mut self.written.edit,
                    &mut self.written.text,
                    "",
                );
                // The letters that count, in the groups of the paper.
                let mut shown: Str<40> = Str::new();
                let letters = self.written.text.chars().filter(char::is_ascii_alphanumeric);
                for (i, c) in letters.take(28).enumerate() {
                    shown.push_str(if i > 0 && i % 4 == 0 { " " } else { "" });
                    shown.push(c.to_ascii_uppercase());
                }
                let full = shown.len() == 34;
                ui.c.quiet_text(8, y + 44, &shown, &TERM6, Ink::Black);
                shown.wipe();
                let leave = ui.button(Rect::new(8, 170, 106, 26), s.cancel);
                let mut next = Button::new(s.next).enter();
                if !full {
                    next = next.disabled(s.recovery_long);
                }
                if ui.button(Rect::new(126, 170, 106, 26), next) {
                    match of_backup {
                        None => self.step = Step::New,
                        // Nothing is asked where nothing is locked.
                        Some(i) if style == LockStyle::Off => return self.open_backup(cx, i),
                        Some(_) => self.step = Step::Old,
                    }
                } else if leave || ui.key(Key::Backspace) {
                    return Nav::Back;
                }
            }
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Notice(Notice::Changed) { self.answer(cx) } else { Nav::Stay }
    }

    fn is_alone(&self) -> bool {
        self.what == what::DEVICE
    }
}
