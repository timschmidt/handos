//! The shell runs the screens: it sends events to the right layer, keeps the
//! way back, shows menus, questions, toasts and banners, and draws it all.
//!
//! From top to bottom the layers are: banner, menu or question, sheet,
//! screen. An event goes to the topmost layer only; the banner takes touches
//! but no keys.
//!
//! The loop of the firmware and the simulator:
//!
//! ```text
//! loop {
//!     wait for a key, a touch, a notice, or the time shell.due()
//!     shell.switch(..) / shell.touch(..) / shell.notify(..) / shell.tick(..)
//!     if shell.take_dirty() { shell.draw(sys, &mut panel, now); show the panel }
//! }
//! ```

use crate::screen::{Cx, Entry, Gone, Message, Nav, Notice, Question, Recent, Reply, Resume, Stack, Wishes};
use crate::screens::card_reader;
use crate::screens::computers::Late;
use crate::screens::phone;
use crate::screens::pin::what;
use crate::screens::usb;
use crate::screens::zone::FIRST_TIME;
use crate::screens::{AppScreen, Id, launcher};
use crate::services::{
    AppAsk, CardFault, DateTime, Erased, Feature, Flag, Lock, LockStyle, Pairing, Pref, Radio, Record, SyncNews,
    System, is_missed, large, movement, unread,
};
use crate::strings::{EN, Strings, figures, time};
use crate::usage::{Front, Usage};
use crate::zones;
use hand_hid::{Layout, Typist};
use hand_rune_abi::host::Asked;
use hand_ui::tokens::{motion, screen};
use hand_ui::{
    BANNER_H, Banner, Button, Canvas, Dialog, Done, Gesture, Input, Key, Keyboard, Menu, MenuEvent, Movement, Point,
    Press, Refused, Request, SCREEN, Sideways, Status, Str, Surface, Switch, Symbol, Symbols, TextNews, TextTools,
    Told, Touch, Ui, UiState, icons, signal_bars, text,
};

/// The commands of a text, in the order of `Strings::text_menu`. They work
/// after `sym` without the menu, so no app's menu may use them.
pub const TEXT_LETTERS: [char; 5] = ['C', 'X', 'V', 'A', 'Z'];

/// Apps in the switcher, with the one that is open.
const RECENT: usize = 7;

const MINUTE: u64 = 60_000;

/// How long a password stays on the clipboard, ms.
const SECRET_MS: u64 = MINUTE;

/// How long a banner stays, ms.
const BANNER_MS: u64 = 5000;
/// 15 pictures a second, in place of 30.
const SLOW_PICTURE: u64 = 2 * motion::FRAME;

/// Pixels of a sheet of height `h`, opened at `since`, that are still to come.
/// It unrolls where it will stay and does not slide there. A black pixel that
/// is white for a moment gets its charge back but not its darkness: the frame
/// and the letters of a sheet that slid left grey traces on their way, and
/// that on the line under the title, black on every page, stayed for good.
pub(crate) fn slide(ui: &mut Ui<'_>, since: u64, h: i32) -> i32 {
    let lag = if ui.slides() { lag(ui.now, since, h) } else { 0 };
    if lag > 0 {
        ui.wake_at(ui.now + motion::FRAME);
    }
    lag
}

/// The first frame shows the first step already: an answer must be seen at
/// once.
fn lag(now: u64, since: u64, h: i32) -> i32 {
    let gone = (now.saturating_sub(since) + motion::FRAME).min(motion::SLIDE);
    h * (motion::SLIDE - gone) as i32 / motion::SLIDE as i32
}

/// A screen's context. Not a method, because the layer that uses it is
/// borrowed from `self` as well.
macro_rules! cx {
    ($shell:ident, $sys:expr, $now:expr, $opened:expr, $ctrl:expr) => {
        cx!($shell, $sys, $now, $opened, $ctrl, Some(&mut $shell.tools))
    };
    ($shell:ident, $sys:expr, $now:expr, $opened:expr, $ctrl:expr, $tools:expr) => {
        Cx {
            sys: &mut *$sys,
            s: $shell.strings,
            now: $now,
            wishes: &mut $shell.wishes,
            opened: $opened,
            ctrl: $ctrl,
            tools: $tools,
            recent: $shell.recent.get(..$shell.recents).unwrap_or(&[]),
            app: $shell.app,
            usage: $shell.usage.all(),
        }
    };
}

/// What a locked device may show, whoever asks for it. Everything else waits
/// behind the lock.
fn is_open_to_all(sys: &dyn System, id: Id, arg: u32) -> bool {
    match id {
        Id::Boot | Id::Lock | Id::Alarm | Id::PowerMenu => true,
        Id::InCall => phone::call(sys).is_some(),
        Id::Pin | Id::Recover => arg == what::DEVICE,
        _ => false,
    }
}

/// A living screen.
struct Layer {
    screen: AppScreen,
    ui: UiState,
    id: Id,
    arg: u32,
    opened: u64,
}

/// A small thing over everything but the banner.
enum Modal {
    /// The screen's own menu.
    Menu(Menu),
    /// The list of a pop-up trigger.
    Choice(Menu),
    /// Copy, cut and paste, after a hold on a text.
    Text(Menu),
    /// And what the screen reader says of it, if not all.
    Question(Question, Option<&'static str>),
    Symbols(Symbols),
    /// Something that the owner has to know, with one button.
    Told(&'static str, Str<192>, Late),
    /// What was erased: it comes again until its button was used.
    Erased(Str<192>, Late),
}

struct Over {
    modal: Modal,
    ui: UiState,
    opened: u64,
    /// If a finger has opened it.
    late: Option<Late>,
}

/// A finger that bounces must not choose from what its tap has opened: the
/// menu may have "Delete" where the finger is.
const BOUNCE: u64 = 250;

/// The shell's own question, whatever screen it is asked over: whether to
/// delete for good what the trash has no room for.
const FOR_GOOD: u32 = u32::MAX;
/// The network's time in place of the clock's. Not next to the others: a screen has one there.
const OTHER_TIME: u32 = u32::MAX - 0x100;

/// News at the top, and the screen that a tap on it opens.
struct News {
    banner: Banner,
    to: (Id, u32),
    /// It came in then.
    opened: u64,
    since: u64,
    /// The five seconds begin when somebody is there: the next key or touch.
    waits: bool,
}

struct Toast {
    text: Str<112>,
    undo: Option<Gone>,
    until: u64,
    /// For the screen reader, in place of the text.
    said: Option<&'static str>,
}

/// See the [module's](self) description.
pub struct Shell {
    stack: Stack,
    top: Layer,
    sheet: Option<Layer>,
    over: Option<Over>,
    toast: Option<Toast>,
    /// It comes back once the private notes are open.
    behind_pin: Option<Gone>,
    banner: Option<News>,
    /// News that came while something was open; the last one is shown when
    /// it closes.
    held_banner: Option<News>,
    keyboard: Keyboard,
    /// The external one, if there is one.
    typist: Typist,
    touch: Touch,
    wishes: Wishes,
    tools: TextTools,
    /// Apps by their last use; the first `recents` places are taken.
    recent: [Recent; RECENT],
    recents: usize,
    /// When a copied password is forgotten, unless something else was copied.
    forget_clip: Option<(u64, u32)>,
    /// The copy that programs know of.
    shared: u32,
    /// The screen on top, also while it is borrowed.
    app: Option<usize>,
    usage: Usage,
    strings: &'static Strings,
    wake: Option<u64>,
    /// The last key or touch, for [`Shell::due`] and the two times below.
    used: u64,
    lock_ms: Option<u64>,
    vault_ms: Option<u64>,
    /// How much moves, as its owner has chosen.
    movement: Movement,
    /// The question about USB waits until nothing lies over the screen.
    ask_usb: bool,
    /// So does the page about a crash until the device is unlocked: its Home
    /// must not lead past the lock.
    ask_crash: bool,
    /// So does what a computer wants, and how its sync has ended.
    ask_sync: bool,
    /// The question of a program for which a sheet was opened.
    asked: Option<u32>,
    /// For the screen reader with the next picture: see [`Told::Speak`].
    speak: Option<(bool, bool)>,
    /// When it was asked for last.
    spoke: Option<u64>,
    dirty: bool,
}

/// The screen reader's key within this time again: letter by letter.
const TWICE: u64 = 600;

/// Not the lock, and not the page for its code.
fn is_no_lock(e: &Entry) -> bool {
    e.id != Id::Lock && (e.id, e.arg) != (Id::Pin, what::DEVICE)
}

fn min(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    a.into_iter().chain(b).min()
}

impl Shell {
    /// Starts with the start-up screen.
    pub fn new(sys: &mut dyn System, now: u64) -> Self {
        Self::starting_at(sys, Id::Boot, 0, now)
    }

    /// Starts with any screen; Back leads nowhere from there.
    pub fn starting_at(sys: &mut dyn System, id: Id, arg: u32, now: u64) -> Self {
        let entry = Entry { id, arg, resume: Resume::default() };
        let mut s = Self {
            stack: Stack::default(),
            top: Layer { screen: AppScreen::create(id), ui: UiState::default(), id, arg, opened: now },
            sheet: None,
            over: None,
            toast: None,
            behind_pin: None,
            banner: None,
            held_banner: None,
            keyboard: Keyboard::new(),
            typist: Typist::new(),
            touch: Touch::new(),
            wishes: Wishes::default(),
            tools: TextTools::new(),
            recent: [Recent { app: 0, place: Str::new(), entry }; RECENT],
            recents: 0,
            forget_clip: None,
            shared: 0,
            app: launcher::app_of(id, 0),
            usage: Usage::new(now),
            strings: sys.words(),
            wake: None,
            ask_usb: false,
            speak: None,
            spoke: None,
            ask_crash: false,
            ask_sync: false,
            asked: None,
            used: now,
            lock_ms: None,
            vault_ms: None,
            movement: Movement::Full,
            dirty: true,
        };
        s.enter(sys, id, arg, None, now);
        s
    }

    /// The screen that is shown, below any sheet.
    #[must_use]
    pub fn screen(&self) -> Id {
        self.top.id
    }

    /// Whether the open page is about the time, or needs it: then it is worth
    /// some current to find out.
    #[must_use]
    pub fn shows_clock(&self) -> bool {
        match self.top.id {
            Id::Maps | Id::Sensors | Id::Clock => true,
            Id::SettingsPage => self.top.arg == crate::screens::TIME_PAGE,
            _ => false,
        }
    }

    /// What the owner has to do with now, also if that is a sheet.
    #[must_use]
    pub fn front(&self) -> Id {
        self.sheet().unwrap_or(self.top.id)
    }

    /// The sheet over it.
    #[must_use]
    pub fn sheet(&self) -> Option<Id> {
        self.sheet.as_ref().map(|l| l.id)
    }

    /// True once after something changed: draw now.
    pub fn take_dirty(&mut self) -> bool {
        core::mem::take(&mut self.dirty)
    }

    /// The next picture may come at this time, if the one before came at `last`.
    /// The first after a rest comes at once. Whoever draws waits so long, and
    /// draws what is true then: the last place of a finger is never lost.
    /// `saves`: the battery is to last.
    #[must_use]
    pub fn next_picture(&self, saves: bool, last: u64) -> u64 {
        // A game looks after its own pace, and could not be played else.
        let slow = saves || self.movement != Movement::Full && !self.moves();
        last + if slow { SLOW_PICTURE } else { 0 }
    }

    /// When [`Shell::tick`] has to be called, if nothing happens before.
    #[must_use]
    pub fn due(&self) -> Option<u64> {
        if (self.ask_usb || self.ask_sync || self.held_banner.is_some() && self.banner.is_none()) && self.is_clear() {
            return Some(0);
        }
        if self.ask_crash && !self.top.screen.get().is_alone() {
            return Some(0);
        }
        let timers = min(
            self.forget_clip.map(|f| f.0),
            min(
                self.toast.as_ref().map(|t| t.until),
                self.banner.as_ref().filter(|b| !b.waits).map(|b| b.since + BANNER_MS),
            ),
        );
        let after = |ms: Option<u64>| ms.map(|ms| self.used + ms);
        let idle = min(after(self.lock_ms), after(self.vault_ms));
        let keys = min(self.keyboard.due(), self.typist.due());
        min(min(self.wake, timers), min(min(keys, self.touch.due()), idle))
    }

    /// Takes over the settings that are the shell's to obey.
    fn obey(&mut self, sys: &dyn System) {
        let at = |p| usize::try_from(sys.pref(p)).unwrap_or(0);
        let hold = [300, 500, 800, 1200].get(at(Pref::HoldTime)).copied().unwrap_or(500);
        (self.keyboard.hold_ms, self.touch.hold_ms) = (hold, hold);
        self.keyboard.repeat_ms = [300, 400, 700].get(at(Pref::RepeatTime)).copied();
        self.typist.repeat_ms = self.keyboard.repeat_ms;
        self.typist.layout = Layout::ALL.get(at(Pref::KeyLayout)).copied().unwrap_or(Layout::Us);
        self.movement = movement(sys);
        const TIMES: [u64; 3] = [MINUTE, 5 * MINUTE, 15 * MINUTE];
        let locks = !self.is_locked(sys) && phone::call(sys).is_none();
        // Whoever waits for a computer does not touch the device meanwhile.
        let least = match () {
            () if sys.syncing().is_some() => 15 * MINUTE,
            // Or speaks for an app, once: that takes ten at most.
            () if matches!(sys.app_ask(), Some((_, AppAsk::Sound(_)))) => 11 * MINUTE,
            () if sys.pairing() != Pairing::Off => 5 * MINUTE,
            () => 0,
        };
        // Nor does whoever copies to the card, which a lock would take away.
        let works = |t: u64| card_reader::quiet(sys).is_some_and(|q| q < t.max(5 * MINUTE));
        let lock = TIMES.get(at(Pref::LockAfter)).map(|t| least.max(*t));
        self.lock_ms = lock.filter(|t| locks && !works(*t));
        let open = sys.lock_style() != LockStyle::Off && (sys.is_open(Lock::Vault) || sys.is_open(Lock::Notes));
        self.vault_ms = TIMES.get(at(Pref::LockVault)).map(|t| least.max(*t)).filter(|_| open);
    }

    /// Locks what nobody has used for a while.
    fn idle(&mut self, sys: &mut dyn System, now: u64) {
        let over = |ms: Option<u64>| ms.is_some_and(|ms| now >= self.used + ms);
        let (lock, vault) = (over(self.lock_ms), over(self.vault_ms));
        if vault {
            self.lock_vault(sys, now);
        }
        if lock {
            self.lock(sys, now);
        }
    }

    /// Whether somebody has to unlock the device before anything else, also
    /// if that takes no code.
    #[must_use]
    pub fn is_locked(&self, sys: &dyn System) -> bool {
        // Behind an alarm there can be a lock too.
        let behind = self.top.id == Id::Alarm && self.stack.last().is_some_and(|e| e.id == Id::Lock);
        // Nothing is there yet that a lock would guard.
        let early = self.top.id == Id::Boot || self.top.id == Id::Setup && sys.lock_style() == LockStyle::Off;
        !sys.is_open(Lock::Device) || self.top.id == Id::Lock || behind || early
    }

    /// Whether this screen must not open now.
    fn is_barred(&self, sys: &dyn System, id: Id, arg: u32) -> bool {
        (!sys.is_open(Lock::Device) || self.top.id == Id::Lock) && !is_open_to_all(sys, id, arg)
    }

    /// Locks the device. An alarm that rings stays, so that anybody can end
    /// it, and what lies behind it is the lock.
    fn lock(&mut self, sys: &mut dyn System, now: u64) {
        self.close_all();
        // An app of somebody else does not come back by itself: a page like that
        // of the PIN, right after the PIN, would be taken for the second try.
        if matches!(self.top.id, Id::RuneApp | Id::Output) && sys.program_by(self.top.arg).is_some_and(|p| p.foreign) {
            self.home(sys, now);
        }
        if self.top.id != Id::Alarm {
            return self.go(sys, Id::Lock, 0, now);
        }
        self.toast = None;
        for l in [Lock::Device, Lock::Vault, Lock::Notes] {
            sys.close(l);
        }
        self.forget_secrets();
        self.stack.retain(is_no_lock);
        self.stack.push(Entry { id: Id::Lock, arg: 0, resume: Resume::default() });
        (self.lock_ms, self.dirty) = (None, true);
    }

    /// A banner is not for everybody's eyes, and an app must not cover the line
    /// that says who asks for a permission. It comes when that is answered.
    fn hides_banner(&self, sys: &mut dyn System) -> bool {
        let mut asks = false;
        if self.top.id == Id::RuneApp && self.sheet.is_none() {
            sys.stage(&mut |s, _, _, _| asks = s.question().is_some_and(|q| matches!(q.what, Asked::Permit { .. })));
        }
        asks || self.is_locked(sys)
    }

    /// Closes what the PIN guards, and forgets what came out of it.
    fn lock_vault(&mut self, sys: &mut dyn System, now: u64) {
        // While what was typed can still be sealed.
        self.leave(sys, now);
        sys.close(Lock::Vault);
        sys.close(Lock::Notes);
        self.forget_secrets();
        // It could not be read any more.
        self.toast.take_if(|t| matches!(t.undo, Some(Gone::Secret(_))));
        self.dirty = true;
    }

    /// No password stays on the clipboard, and no text that Undo would bring
    /// back.
    fn forget_secrets(&mut self) {
        if let Some((_, copies)) = self.forget_clip.take()
            && copies == self.tools.copies()
        {
            self.tools.forget_clip();
        }
        self.tools.forget_steps();
        // The name of a record that has become private since.
        for r in self.recent.iter_mut().filter(|r| record_of(r.entry.id).is_some()) {
            r.place.wipe();
        }
    }

    /// The clipboard goes both ways between the screens and the programs in
    /// Rune, but never a password.
    fn trade(&mut self, sys: &mut dyn System, now: u64) {
        if !core::ptr::eq(self.strings, sys.words()) {
            self.dirty = true;
        }
        self.strings = sys.words();
        let tools = &mut self.tools;
        // First what they left: it may be the order to wipe it.
        sys.clip_news(&mut |text| match text {
            Some(t) => _ = tools.copy(t),
            None => tools.forget_clip(),
        });
        if self.shared != tools.copies() {
            self.shared = tools.copies();
            let secret = self.forget_clip.is_some_and(|f| f.1 == self.shared);
            sys.share_clip((!secret).then_some(&*tools.clip));
        }
        if sys.alarm_news() && is_missed(sys) {
            self.show_toast(self.strings.missed_set, None, now);
        }
    }

    // -- events ---------------------------------------------------------------

    /// A key switch went down or up.
    pub fn switch(&mut self, sys: &mut dyn System, s: Switch, down: bool, now: u64) {
        // A sticky modifier shows in the title bar.
        self.dirty = true;
        self.somebody(now);
        sys.note_use();
        self.obey(sys);
        self.trade(sys, now);
        self.play(sys, Some((s, down)), now);
        for p in self.keyboard.switch(s, down, now, self.mode()) {
            self.press(sys, p, now);
        }
        self.hear_computers(sys, now);
    }

    /// A key of an external keyboard went down or up; `None`: that keyboard is
    /// gone, and nothing is held any more. Only for one that the owner has paired.
    /// It can do no more than the built-in keys, and nothing of what has a key
    /// there for the owner alone: see [`hand_hid::typist`].
    pub fn outer_key(&mut self, sys: &mut dyn System, change: Option<hand_hid::Change>, now: u64) {
        self.obey(sys);
        self.trade(sys, now);
        let Some(c) = change else {
            while let Some(s) = self.typist.release() {
                self.play_outer(sys, s, false, now);
            }
            return;
        };
        self.somebody(now);
        sys.note_use();
        let strokes = self.typist.change(c, now, self.mode());
        if let Some((s, down)) = strokes.switch {
            self.play_outer(sys, s, down, now);
        }
        for p in strokes.presses.into_iter().flatten() {
            self.press(sys, p, now);
        }
        self.hear_computers(sys, now);
    }

    /// The test of the keys is about the built-in ones.
    fn play_outer(&mut self, sys: &mut dyn System, s: Switch, down: bool, now: u64) {
        if self.top.id != Id::HardwareStep {
            self.play(sys, Some((s, down)), now);
        }
    }

    /// The last key or touch, ms.
    #[must_use]
    pub fn used(&self) -> u64 {
        self.used
    }

    /// The fingers on the screen now; none after the last one left.
    pub fn touch(&mut self, sys: &mut dyn System, fingers: &[Point], now: u64) {
        if !fingers.is_empty() {
            self.somebody(now);
            sys.note_use();
        }
        self.obey(sys);
        self.trade(sys, now);
        for g in self.touch.report(now, fingers) {
            self.gesture(sys, g, now);
        }
        self.hear_computers(sys, now);
    }

    /// The time named by [`Shell::due`] has come.
    pub fn tick(&mut self, sys: &mut dyn System, now: u64) {
        self.obey(sys);
        self.trade(sys, now);
        // The current changes also while the same app stays in front.
        if self.usage.is_due(now) {
            self.measure(sys, now);
        }
        self.idle(sys, now);
        for p in self.keyboard.poll(now, self.mode()) {
            self.press(sys, p, now);
        }
        if let Some(p) = self.typist.poll(now, self.mode()) {
            self.press(sys, p, now);
        }
        if let Some(g) = self.touch.poll(now) {
            self.gesture(sys, g, now);
        }
        if self.ask_crash && !self.top.screen.get().is_alone() {
            self.show_crash(sys, now);
        }
        if self.ask_usb && self.is_clear() {
            self.go(sys, Id::Usb, 0, now);
        }
        if self.is_clear()
            && self.banner.is_none()
            && let Some(b) = self.held_banner.take()
        {
            self.banner = Some(News { opened: now, since: now, ..b });
            self.dirty = true;
        }
        if let Some((_, copies)) = self.forget_clip.take_if(|f| now >= f.0)
            && copies == self.tools.copies()
        {
            self.tools.forget_clip();
        }
        if self.toast.as_ref().is_some_and(|t| now >= t.until) {
            self.toast = None;
            self.dirty = true;
        }
        if self.banner.as_ref().is_some_and(|b| !b.waits && now >= b.since + BANNER_MS) {
            self.banner = None;
            self.dirty = true;
        }
        if self.wake.is_some_and(|w| now >= w) {
            self.wake = None;
            self.dirty = true;
            self.play(sys, None, now);
        }
        self.hear_programs(sys, now);
        self.hear_computers(sys, now);
    }

    /// What a computer that syncs has for the owner. Nothing of it comes over
    /// the lock, or over something that is open. And the system hears whether
    /// the page with the code for pairing is in front.
    fn hear_computers(&mut self, sys: &mut dyn System, now: u64) {
        let locked = self.is_locked(sys);
        if !locked && self.is_clear() {
            if let Some(e) = sys.erased() {
                let body = self.erased_text(sys, &e);
                self.open_over(Modal::Erased(body, Late::new(now)), now);
                self.dirty = true;
            } else if let Some(n) = sys.sync_news() {
                self.tell_sync(n, now);
            } else if sys.asked().is_some() {
                self.go(sys, Id::ComputerAsks, 0, now);
            }
        }
        self.ask_sync = !locked && sys.asked().is_some() && self.sheet() != Some(Id::ComputerAsks);
        let paired = sys.pairing();
        sys.show_pairing(self.top.id == Id::Pair && self.is_clear() && !locked);
        self.dirty |= sys.pairing() != paired;
        self.hear_asks(sys, locked, now);
    }

    /// What a program wants of the owner has a sheet over it, as long as the
    /// question is there; and the system hears whether the owner sees it.
    fn hear_asks(&mut self, sys: &mut dyn System, locked: bool, now: u64) {
        let ask = sys.app_ask();
        if let Some((number, what)) = ask {
            if self.asked != Some(number) && self.sheet() == Some(Id::AppAsks) {
                // That was for the question before.
                (self.sheet, self.over) = (None, None);
            }
            let here = self.is_clear() && matches!(self.top.id, Id::RuneApp | Id::Output);
            if !locked && here && self.asked != Some(number) {
                self.asked = Some(number);
                self.go(sys, Id::AppAsks, self.top.arg, now);
            }
            // Nothing may lie over the sheet that says that it records.
            let hides = self.over.is_some() && matches!(what, AppAsk::Sound(_));
            sys.show_ask((!locked).then_some(self.top.id), self.sheet().filter(|_| !hides));
            self.dirty |= sys.app_ask() != ask;
        }
        if sys.app_ask().is_none() {
            self.asked = None;
            if self.sheet() == Some(Id::AppAsks) {
                (self.sheet, self.over, self.dirty) = (None, None, true);
            }
        }
    }

    fn erased_text(&self, sys: &dyn System, e: &Erased) -> Str<192> {
        let s = self.strings;
        let mut out: Str<192> = match &e.at {
            Some(t) => text!("{}: ", self.date_and_time(sys, t)),
            None => Str::new(),
        };
        out.push_str(s.erased_why);
        let counts = [(e.secrets, s.erased_secrets), (e.private, s.erased_private)];
        let counts = counts.into_iter().filter(|c| c.0 > 0).map(|(n, forms)| s.count(n.into(), forms));
        let pairing = e.paired.then(|| s.erased_pairing.into());
        for (i, what) in counts.chain(pairing).enumerate() {
            out.push_str(if i > 0 { ", " } else { "" });
            out.push_str(&what);
        }
        out.push('.');
        if e.at.is_none() {
            out.push(' ');
            out.push_str(s.erased_no_time);
        }
        out
    }

    /// "Thu 24 Dec 2026, 10:41"
    fn date_and_time(&self, sys: &dyn System, t: &DateTime) -> Str<40> {
        let at = time(u16::try_from(t.minutes()).unwrap_or(0), sys.pref(Pref::Hours24) != 0);
        text!("{} {}, {at}", self.strings.short_date(t), t.year)
    }

    /// Closes the page of an entry that a computer has deleted.
    fn leave_gone(&mut self, sys: &mut dyn System, now: u64) {
        if is_gone(sys, self.top.id, self.top.arg) {
            // With whatever lies over it: that was about the entry.
            (self.sheet, self.over) = (None, None);
            self.back(sys, now);
        }
    }

    fn tell_sync(&mut self, n: SyncNews, now: u64) {
        let s = self.strings;
        let of = |[a, b]: [&str; 2], name: &str| -> Str<192> { text!("{a}{name}{b}") };
        let words = match n {
            SyncNews::Paired(name) => of(s.now_paired, &name),
            SyncNews::Unpaired(name) => of(s.now_unpaired, &name),
            SyncNews::Synced { name, written, deleted } => {
                let mut out = of(s.synced_with, &name);
                for (n, forms) in [(written, s.entries_changed), (deleted, s.entries_deleted)] {
                    if n > 0 {
                        out.push_str(" · ");
                        out.push_str(&s.count(n as usize, forms));
                    }
                }
                out
            }
            SyncNews::Files { name, came, all, out } => {
                let files = s.count(all as usize, s.file_count);
                let what: Str<48> =
                    if came == all { files.as_str().into() } else { text!("{came} {} {files}", s.of_word) };
                let [a, b] = if out { s.files_went } else { s.files_came };
                text!("{what}{a}{name}{b}")
            }
            SyncNews::KeptBoth => s.kept_both.into(),
            SyncNews::BrokeOff(name) => {
                let body = of(s.broke_off, &name);
                self.open_over(Modal::Told(s.broke_off_head, body, Late::new(now)), now);
                self.dirty = true;
                return;
            }
        };
        self.show_toast(&words, None, now);
        self.dirty = true;
    }

    /// Tells the screen of a key switch, or that time has passed.
    fn play(&mut self, sys: &mut dyn System, key: Option<(Switch, bool)>, now: u64) {
        let clear = self.is_clear();
        let mut cx = cx!(self, sys, now, self.top.opened, false);
        let screen = self.top.screen.get_mut();
        match key {
            Some((s, down)) if clear => screen.switch(&mut cx, s, down),
            Some(_) => return,
            None => screen.beat(&mut cx, !clear),
        }
        self.grant(sys, now);
    }

    /// Something small moves on the screen by itself, and nothing lies over
    /// it: see [`Screen::moves`](crate::Screen::moves).
    #[must_use]
    pub fn moves(&self) -> bool {
        self.is_clear() && self.top.screen.get().moves()
    }

    /// Somebody presses or touches something.
    fn somebody(&mut self, now: u64) {
        self.used = now;
        if let Some(b) = self.banner.as_mut().filter(|b| b.waits) {
            (b.since, b.waits) = (now, false);
        }
    }

    /// What programs in Rune have for the shell: another screen to open, and
    /// messages, one after the other.
    fn hear_programs(&mut self, sys: &mut dyn System, now: u64) {
        if let Some((id, arg)) = sys.way_news()
            // The owner may have left the program meanwhile.
            && matches!(self.top.id, Id::RuneApp | Id::Output)
            && self.sheet.is_none()
            && (id, arg) != (self.top.id, self.top.arg)
        {
            self.go(sys, id, arg, now);
        }
        if self.banner.is_none()
            && self.held_banner.is_none()
            && self.is_clear()
            && !sys.flag(Flag::Silent)
            && let Some((id, text)) = sys.banner_news()
        {
            // Whatever the text says, HandOS says whose it is.
            // An app may have the name of a person who writes messages.
            let p = sys.program_by(id).unwrap_or_default();
            let icon = if p.foreign { &icons::PERSON } else { &icons::OWN };
            let banner = Banner { icon, head: p.name.as_str().into(), when: self.strings.an_app.into(), text };
            self.banner = Some(News { banner, to: (Id::RuneApp, id), opened: now, since: now, waits: true });
            self.dirty = true;
        }
    }

    fn show_crash(&mut self, sys: &mut dyn System, now: u64) {
        self.ask_crash = false;
        self.close_all();
        self.go(sys, Id::Crash, 0, now);
    }

    /// Something happened outside.
    pub fn notify(&mut self, sys: &mut dyn System, n: Notice, now: u64) {
        self.dirty = true;
        self.trade(sys, now);
        let alone = self.top.screen.get().is_alone();
        match n {
            Notice::Alarm => {
                self.close_all();
                self.go(sys, Id::Alarm, 0, now);
            }
            // Something that rings covers the page of the start, which does
            // not hear this then. Nobody must come back to it: no key leads on
            // from there.
            Notice::Started if self.top.id != Id::Boot => self.stack.retain(|e| e.id != Id::Boot),
            Notice::Call if phone::is_there(sys) && self.top.id != Id::InCall => {
                self.close_all();
                self.go(sys, Id::InCall, 0, now);
            }
            // In the list of calls and on the lock screen it stands anyway.
            Notice::MissedCall { from } if phone::is_there(sys) && !alone => {
                let s = self.strings;
                let banner = Banner { icon: &icons::CALL, head: from, when: s.now.into(), text: s.missed_call.into() };
                self.show_news(News { banner, to: (Id::Phone, 1), opened: now, since: now, waits: false });
            }
            Notice::Crashed if alone => self.ask_crash = true,
            Notice::Crashed => self.show_crash(sys, now),
            // Never in place of a sheet with something typed into it.
            Notice::UsbConnected if !usb::is_built(sys) || card_reader::quiet(sys).is_some() => {}
            Notice::UsbConnected if !alone && !self.is_clear() => self.ask_usb = true,
            Notice::UsbConnected if !alone => self.go(sys, Id::Usb, 0, now),
            Notice::UsbGone => {
                self.ask_usb = false;
                if self.sheet() == Some(Id::Usb) {
                    self.sheet = None;
                }
            }
            Notice::NotSaved { full } => {
                let s = self.strings;
                self.show_toast(if full { s.store_full } else { s.store_bad }, None, now);
            }
            Notice::Refused(text) | Notice::Told(text) => self.show_toast(text, None, now),
            Notice::Card(slot) => self.show_toast(self.strings.card_news[slot as usize], None, now),
            Notice::CardNotWritten { full } => self.tell_card_fault(sys, full, now),
            Notice::Battery(low) => {
                let s = self.strings;
                let [head, text] = s.battery_low[low as usize];
                let banner = Banner { icon: &icons::ALERT, head: head.into(), when: s.now.into(), text: text.into() };
                let news = News { banner, to: (Id::Power, 0), opened: now, since: now, waits: true };
                // Behind a lock or a sheet it waits its turn.
                *if self.is_clear() { &mut self.banner } else { &mut self.held_banner } = Some(news);
            }
            // One that nobody could open, as the radio only listens, waits for the app without a word.
            Notice::Message { .. } if !sys.built(Feature::App(Id::Messages)) => {}
            Notice::Message { from, text, chat, stranger } if !alone && !sys.flag(Flag::Silent) => {
                // In a place that no long name can push out of sight.
                let when = if stranger { self.strings.stranger } else { self.strings.now }.into();
                let banner = Banner { icon: &icons::STATUS_MESSAGE, head: from, when, text };
                self.show_news(News { banner, to: (Id::Messages, chat), opened: now, since: now, waits: false });
            }
            _ => {}
        }
        // A program may have ended with this as its last word.
        self.hear_programs(sys, now);
        self.message(sys, Message::Notice(n), now);
        if n == Notice::Changed {
            self.leave_gone(sys, now);
        }
        self.ask_zone(sys, now);
        self.hear_computers(sys, now);
        // After the start perhaps nobody ever touches it, and it has to lock itself all the same.
        self.obey(sys);
    }

    /// A banner of what can be found elsewhere too. One of a program that nobody has seen yet is not lost to it.
    fn show_news(&mut self, b: News) {
        if self.is_clear() {
            self.held_banner = self.banner.replace(b).filter(|b| b.waits).or(self.held_banner.take());
        } else if self.held_banner.as_ref().is_none_or(|b| !b.waits) {
            self.held_banner = Some(b);
        }
    }

    fn tell_card_fault(&mut self, sys: &mut dyn System, full: bool, now: u64) {
        let s = self.strings;
        let fault = sys.card_fault();
        if let Some(CardFault::NoTrash(name)) = fault
            && self.is_clear()
            && !self.is_locked(sys)
        {
            // It said that this is deleted, and offered to undo it.
            self.toast = None;
            let body = text!("{}{name}{}", s.no_trash_ask[0], s.no_trash_ask[1]);
            let q = Question { id: FOR_GOOD, head: s.card_full, body, icon: Some(&icons::ALERT), yes: s.delete };
            return self.open_over(Modal::Question(q, None), now);
        }
        if let Some(CardFault::NotDone(what, name, why)) = fault {
            let (head, why) = (s.errands[what as usize], s.card_troubles[why as usize]);
            // A copy may have run for minutes: elsewhere it does not stand in
            // the way.
            if self.top.id == Id::Files && self.is_clear() {
                let body = text!("“{name}”: {why}");
                return self.open_over(Modal::Told(head, body, Late::new(now)), now);
            }
            let words: Str<96> = text!("{head}: {why}");
            return self.show_toast(&words, None, now);
        }
        self.show_toast(if full { s.card_full } else { s.card_unwritten }, None, now);
    }

    /// What the keyboard should produce for whatever has the focus.
    fn mode(&self) -> hand_ui::Mode {
        match (&self.over, &self.sheet) {
            (Some(o), _) => o.ui.mode(),
            (_, Some(s)) => s.ui.mode(),
            _ => self.top.ui.mode(),
        }
    }

    /// A key press, after the [`Keyboard`].
    pub fn press(&mut self, sys: &mut dyn System, p: Press, now: u64) {
        self.dirty = true;
        self.somebody(now);
        self.trade(sys, now);
        let alone = self.active().screen.get().is_alone() || !sys.is_open(Lock::Device);
        match p.key {
            // To an alarm it is one key of many.
            Key::Lock if self.top.id == Id::Alarm => self.lock(sys, now),
            Key::Lock if self.top.id != Id::Lock => return self.lock(sys, now),
            Key::Speak => {
                // A locked device says no more than anybody may see.
                let twice = self.spoke.replace(now).is_some_and(|t| now.saturating_sub(t) < TWICE);
                self.speak = (sys.pref(Pref::Speech) != 0).then_some((twice, !self.is_locked(sys)));
                return;
            }
            Key::PowerMenu => {
                self.close_all();
                return self.go(sys, Id::PowerMenu, 0, now);
            }
            Key::Silent if !self.is_barred(sys, Id::QuickPanel, 0) => {
                let on = !sys.flag(Flag::Silent);
                sys.set_flag(Flag::Silent, on);
                let word = if on { self.strings.silent_on } else { self.strings.silent_off };
                return self.show_toast(word, None, now);
            }
            // Undo has a key too: Z, as on every other computer.
            Key::Command('Z') if self.toast.as_ref().is_some_and(|t| t.undo.is_some()) => return self.undo(sys, now),
            Key::Home if !alone => {
                self.close_all();
                return self.home(sys, now);
            }
            _ => {}
        }
        let Some(Input::Key(p)) = self.input(sys, Input::Key(p), now) else { return };
        if alone || self.over.is_some() {
            return;
        }
        match p.key {
            Key::Backspace | Key::Leave if !p.repeat => self.back(sys, now),
            Key::Menu => self.open_menu(sys, now),
            Key::Command(c) => {
                let m = self.menu(sys, now);
                match m.find(c) {
                    Some(Ok(id)) => self.message(sys, Message::Command(id), now),
                    Some(Err(why)) => self.show_toast(why, None, now),
                    None => {}
                }
            }
            Key::Symbols => self.open_over(Modal::Symbols(Symbols::default()), now),
            Key::QuickPanel | Key::Volume => self.toggle_panel(sys, now),
            _ => {}
        }
    }

    /// A gesture, after [`Touch`].
    pub fn gesture(&mut self, sys: &mut dyn System, g: Gesture, now: u64) {
        self.dirty = true;
        if let Some(to) = self.banner.as_ref().map(|b| b.to).filter(|_| !self.hides_banner(sys)) {
            let status = Status::default();
            let mut st = UiState::default();
            let mut ui = Ui::event(&mut st, &status, Input::Touch(g), now);
            match ui.banner_touched() {
                Some(open) => {
                    self.banner = None;
                    // What is open already would only start anew.
                    if open && to != (self.top.id, self.top.arg) {
                        self.go(sys, to.0, to.1, now);
                    }
                    return;
                }
                None if ui.gesture(hand_ui::Rect::new(0, 0, SCREEN.w, BANNER_H)).is_some() => return,
                None => {}
            }
        }
        if let (Gesture::Tap(p), Some(t)) = (g, &self.toast)
            && t.undo.is_some()
        {
            // The toast lies just above the command bar, whichever way up.
            let (y, height, width) =
                if self.is_turned() { (p.x, SCREEN.w, SCREEN.h) } else { (p.y, SCREEN.h, SCREEN.w) };
            let bar = height - (SCREEN.h - hand_ui::BAR_TOP);
            let high = hand_ui::toast_height(&t.text, width, large(sys));
            if (bar - 14 - high..bar - 4).contains(&y) {
                return self.undo(sys, now);
            }
        }
        self.input(sys, Input::Touch(g), now);
    }

    fn undo(&mut self, sys: &mut dyn System, now: u64) {
        if let Some(gone) = self.toast.take().and_then(|t| t.undo) {
            self.bring_back(sys, gone, now);
        }
    }

    /// Never without a word: what stays where it is says why, or asks for the
    /// PIN and comes back after it.
    fn bring_back(&mut self, sys: &mut dyn System, gone: Gone, now: u64) {
        if gone.bring_back(sys) {
            if let Gone::Thrown(what, _) = gone {
                self.show_toast(self.strings.brought_back[what as usize], None, now);
            }
            self.message(sys, Message::Notice(Notice::Changed), now);
        } else if let Some(why) = gone.why_not(sys, self.strings) {
            self.show_toast(why, None, now);
        } else {
            self.go(sys, Id::Pin, what::NOTES, now);
            self.behind_pin = Some(gone);
        }
    }

    /// Sends an event to the topmost layer; returns it if nobody took it.
    fn input(&mut self, sys: &mut dyn System, input: Input, now: u64) -> Option<Input> {
        if self.over.is_some() {
            return self.over_input(sys, input, now);
        }
        let status = self.status(sys);
        let ctrl = self.keyboard.ctrl() != hand_ui::keys::Sticky::Off;
        let (turned, open) = (self.is_turned(), sys.is_open(Lock::Device));
        let layer = self.sheet.as_mut().unwrap_or(&mut self.top);
        let mut cx = cx!(self, sys, now, layer.opened, ctrl, None);
        let mut ui = event(&mut layer.ui, &status, input, now, turned);
        // A locked device does not show what its owner has copied.
        if open {
            ui = ui.with_tools(&mut self.tools);
        }
        let nav = layer.screen.get_mut().view(&mut ui, &mut cx);
        let done = ui.finish();
        self.follow(sys, nav, now);
        self.grant(sys, now);
        self.serve(sys, &done, now);
        done.unused
    }

    /// Acts on what a pass left behind.
    fn serve(&mut self, sys: &mut dyn System, done: &Done, now: u64) {
        if let Some(s) = &done.say {
            self.show_toast(s, None, now);
        }
        let s = self.strings;
        match done.text {
            Some(TextNews::Menu) => {
                let mut m = Menu::new();
                for (i, (name, letter)) in s.text_menu.iter().zip(TEXT_LETTERS).enumerate() {
                    if letter == 'A' {
                        m.group();
                    }
                    m.item(name, letter, i as u16);
                }
                self.open_over(Modal::Text(m), now);
            }
            Some(TextNews::Copied) => self.show_toast(s.copied, None, now),
            Some(TextNews::NothingSelected) => self.show_toast(s.nothing_selected, None, now),
            Some(TextNews::NothingToUndo) => self.show_toast(s.nothing_to_undo, None, now),
            Some(TextNews::Refused(Refused::NoRoom)) => self.show_toast(s.text_full, None, now),
            Some(TextNews::Refused(Refused::TooLong)) => self.show_toast(s.too_long, None, now),
            None => {}
        }
        match done.request {
            Some(Request::Back) => self.back(sys, now),
            // The name beside the arrow does what the arrow does, if it has no
            // menu.
            Some(Request::Menu) if self.came_from() => {
                if !self.show_menu(sys, now) {
                    self.back(sys, now);
                }
            }
            Some(Request::Menu) => self.open_menu(sys, now),
            Some(Request::RowMenu) => _ = self.show_menu(sys, now),
            Some(Request::QuickPanel) => self.toggle_panel(sys, now),
            Some(Request::Switcher) => {
                self.remember(sys, now);
                self.forget_gone(sys);
                self.go(sys, Id::Switcher, 0, now);
            }
            None => {}
        }
    }

    /// Sends a message to the active screen.
    fn message(&mut self, sys: &mut dyn System, m: Message, now: u64) {
        self.dirty = true;
        let layer = self.sheet.as_mut().unwrap_or(&mut self.top);
        let mut cx = cx!(self, sys, now, layer.opened, false);
        let nav = layer.screen.get_mut().message(&mut cx, m);
        self.follow(sys, nav, now);
        self.grant(sys, now);
    }

    /// Fulfils what a screen asked for through its [`Cx`].
    fn grant(&mut self, sys: &mut dyn System, now: u64) {
        let mut w = core::mem::take(&mut self.wishes);
        if let Some((text, undo)) = w.toast {
            self.show_toast(&text, undo, now);
            self.toast.iter_mut().for_each(|t| t.said = w.said);
        }
        if let Some(gone) = w.back {
            self.bring_back(sys, gone, now);
        }
        if let Some(q) = w.question {
            self.open_over(Modal::Question(q, w.said), now);
        }
        if let Some(m) = w.choice {
            self.open_over(Modal::Choice(m), now);
        }
        if w.ctrl {
            self.keyboard.tap_ctrl(now);
        }
        if let Some(s) = &mut w.secret {
            if self.tools.copy(s).is_ok() {
                self.forget_clip = Some((now + SECRET_MS, self.tools.copies()));
                self.show_toast(self.strings.copied_minute, None, now);
            }
            s.wipe();
        }
        if let Some(s) = w.copy
            && self.tools.copy(&s).is_ok()
        {
            self.show_toast(self.strings.copied, None, now);
        }
        if w.lock_vault {
            self.lock_vault(sys, now);
        }
        if w.lock {
            self.lock(sys, now);
        }
    }

    // -- layers ---------------------------------------------------------------

    fn active(&self) -> &Layer {
        self.sheet.as_ref().unwrap_or(&self.top)
    }

    /// The active layer is drawn for a device that lies on its side.
    fn is_turned(&self) -> bool {
        self.top.screen.get().is_sideways() && self.sheet.as_ref().is_none_or(|s| s.screen.get().turns())
    }

    /// Tells the screen that it goes. It may hear that twice.
    fn leave(&mut self, sys: &mut dyn System, now: u64) {
        let mut cx = cx!(self, sys, now, self.top.opened, false);
        self.top.screen.get_mut().leave(&mut cx);
    }

    /// Nothing lies over the screen, and it is one that may be covered.
    fn is_clear(&self) -> bool {
        self.sheet.is_none() && self.over.is_none() && !self.top.screen.get().is_alone()
    }

    fn close_all(&mut self) {
        // One of a program that nobody has seen yet comes back later.
        self.held_banner = self.banner.take().or(self.held_banner.take()).filter(|b| b.waits);
        (self.sheet, self.over) = (None, None);
    }

    fn show_toast(&mut self, s: &str, undo: Option<Gone>, now: u64) {
        let text = if undo.is_some() { text!("{s} · {}", self.strings.undo) } else { s.into() };
        self.toast = Some(Toast { text, undo, until: now + motion::TOAST, said: None });
    }

    fn open_over(&mut self, modal: Modal, now: u64) {
        let by_touch = self.active().ui.by_touch();
        self.banner = None;
        self.over = Some(Over {
            modal,
            ui: UiState::new(by_touch),
            opened: now,
            late: by_touch.then(|| Late::after(now + BOUNCE)),
        });
    }

    fn menu(&mut self, sys: &mut dyn System, now: u64) -> Menu {
        let layer = self.sheet.as_ref().unwrap_or(&self.top);
        let cx = cx!(self, sys, now, layer.opened, false);
        let mut m = Menu::new();
        layer.screen.get().menu(&cx, &mut m);
        m
    }

    /// The tab and the key look the same on every page, so that they answer
    /// where there is nothing to choose too.
    fn open_menu(&mut self, sys: &mut dyn System, now: u64) {
        if !self.show_menu(sys, now) && !self.active().screen.get().is_alone() {
            self.show_toast(self.strings.no_menu, None, now);
        }
    }

    fn show_menu(&mut self, sys: &mut dyn System, now: u64) -> bool {
        let m = self.menu(sys, now);
        let any = !m.is_empty();
        if any {
            self.open_over(Modal::Menu(m), now);
        }
        any
    }

    fn toggle_panel(&mut self, sys: &mut dyn System, now: u64) {
        if self.sheet() == Some(Id::QuickPanel) {
            self.sheet = None;
        } else if !self.active().screen.get().is_alone() && !self.is_locked(sys) {
            self.go(sys, Id::QuickPanel, 0, now);
        }
    }

    /// Draws or handles the modal; returns what it answered.
    fn over_view(ui: &mut Ui<'_>, over: &mut Modal, opened: u64, s: &Strings) -> Option<Answer> {
        match over {
            Modal::Menu(m) | Modal::Choice(m) | Modal::Text(m) => {
                let lag = slide(ui, opened, ui.menu_height(m));
                ui.menu(m, lag).map(Answer::Menu)
            }
            Modal::Question(q, said) => {
                let d = Dialog { head: q.head, body: &q.body, said: *said, icon: q.icon, ..Dialog::default() };
                let used = ui.dialog(&d, &[Button::new(s.cancel).enter(), Button::new(q.yes)], |_, _| {});
                match used {
                    Some(1) => Some(Answer::Yes),
                    Some(_) => Some(Answer::Close),
                    None => ui.key(Key::Backspace).then_some(Answer::Close),
                }
            }
            Modal::Symbols(st) => ui.symbols(st).map(Answer::Symbol),
            Modal::Told(..) | Modal::Erased(..) => {
                let (head, body, late) = match over {
                    Modal::Told(head, body, late) => (*head, body, late),
                    Modal::Erased(body, late) => (s.erased_head, body, late),
                    _ => return None,
                };
                late.hold_back(ui);
                let d = Dialog { head, body, icon: Some(&icons::ALERT), ..Dialog::default() };
                let used = ui.dialog(&d, &[Button::new(s.ok).enter()], |_, _| {});
                (used.is_some() || ui.key(Key::Backspace)).then_some(Answer::Close)
            }
        }
    }

    fn over_input(&mut self, sys: &mut dyn System, input: Input, now: u64) -> Option<Input> {
        let (status, turned) = (self.status(sys), self.is_turned());
        let over = self.over.as_mut()?;
        let mut ui = event(&mut over.ui, &status, input, now, turned);
        if let Some(l) = &mut over.late {
            l.hold_back_touch(&mut ui);
        }
        let answer = Self::over_view(&mut ui, &mut over.modal, over.opened, self.strings);
        let done = ui.finish();
        self.serve(sys, &done, now);
        match answer {
            None => return done.unused,
            // The strip's keys go to the screen while the sheet stays.
            Some(Answer::Symbol(Symbol::Key(k))) => {
                let over = self.over.take();
                self.input(sys, k.into(), now);
                self.over = over;
            }
            Some(a) => {
                let over = self.over.take();
                match (a, over.map(|o| o.modal)) {
                    (Answer::Symbol(Symbol::Char(c)), _) => _ = self.input(sys, Key::Char(c).into(), now),
                    (Answer::Symbol(Symbol::Ctrl), _) => self.keyboard.tap_ctrl(now),
                    (Answer::Menu(MenuEvent::Pick(id)), Some(Modal::Menu(_))) => {
                        self.message(sys, Message::Command(id), now);
                    }
                    (Answer::Menu(MenuEvent::Pick(id)), Some(Modal::Text(_))) => {
                        let letter = TEXT_LETTERS.get(usize::from(id)).copied().unwrap_or(' ');
                        self.input(sys, Key::Command(letter).into(), now);
                    }
                    (Answer::Menu(MenuEvent::Pick(id)), _) => self.message(sys, Message::Chosen(id), now),
                    (Answer::Yes, Some(Modal::Question(Question { id: FOR_GOOD, .. }, _))) => {
                        if !sys.delete_for_good() {
                            self.show_toast(self.strings.card_busy, None, now);
                        }
                    }
                    (a, Some(Modal::Question(Question { id: OTHER_TIME, .. }, _))) => {
                        sys.choose_time(matches!(a, Answer::Yes));
                    }
                    (_, Some(Modal::Erased(..))) => sys.confirm_erased(),
                    (Answer::Yes, Some(Modal::Question(q, _))) => self.message(sys, Message::Confirmed(q.id), now),
                    _ => {}
                }
            }
        }
        None
    }

    // -- navigation -------------------------------------------------------------

    fn follow(&mut self, sys: &mut dyn System, nav: Nav, now: u64) {
        match nav {
            Nav::Stay => {}
            Nav::Go(id, arg) => self.go(sys, id, arg, now),
            Nav::Replace(id, arg) if self.sheet.take().is_none() => self.enter(sys, id, arg, None, now),
            // A sheet that leads on closes; what it covered is the way back.
            Nav::Replace(id, arg) => self.go(sys, id, arg, now),
            Nav::Back => self.back(sys, now),
            Nav::Home => self.home(sys, now),
            Nav::Reply(r) => {
                if self.sheet.take().is_none() {
                    self.back(sys, now);
                }
                let m = if let Reply::Chosen(i) = r { Message::Chosen(i) } else { Message::Reply(r) };
                self.message(sys, m, now);
            }
            Nav::Switch(i) => {
                let Some(r) = self.recent.get(..self.recents).and_then(|r| r.get(i)).copied() else { return };
                let mut e = r.entry;
                // Deleted since, by a computer or from another page: then the app
                // opens as it does from Home.
                if is_lost(sys, e.id, e.arg) {
                    let Some((id, arg)) = launcher::screen(r.app) else { return };
                    e = Entry { id, arg, resume: Resume::default() };
                }
                if self.is_barred(sys, e.id, e.arg) {
                    return;
                }
                self.home(sys, now);
                self.stack.push(Entry { id: Id::Launcher, arg: 0, resume: Resume::default() });
                self.enter(sys, e.id, e.arg, Some(e.resume), now);
            }
        }
    }

    /// Opens a screen over the present one. Also for notifications. While the
    /// device is locked nothing happens, but for the few screens that belong
    /// to the lock.
    pub fn go(&mut self, sys: &mut dyn System, id: Id, arg: u32, now: u64) {
        if self.is_barred(sys, id, arg) {
            return self.stay_locked(sys, now);
        }
        let (by_touch, was) = (self.active().ui.by_touch(), self.top.id);
        // A menu belongs to the screen that it was opened on.
        self.over = None;
        self.ask_usb &= id != Id::Usb;
        let mut screen = AppScreen::create(id);
        if screen.get_mut().is_sheet() {
            let mut layer = Layer { screen, ui: UiState::new(by_touch), id, arg, opened: now };
            let mut cx = cx!(self, sys, now, now, false);
            layer.screen.get_mut().open(&mut cx, arg);
            self.sheet = Some(layer);
            (self.banner, self.dirty) = (None, true);
            return;
        }
        self.sheet = None;
        self.leave(sys, now);
        // Opening what is open already only starts it anew.
        if id != was || arg != self.top.arg {
            self.stack.push(Entry { id: was, arg: self.top.arg, resume: self.top.screen.get().save() });
        }
        if id == Id::Lock {
            // It guards all that lies below: the page for the PIN there would
            // only ask a second time.
            self.stack.retain(is_no_lock);
        }
        self.enter(sys, id, arg, None, now);
    }

    /// Counts for whatever was in front until now.
    fn measure(&mut self, sys: &dyn System, now: u64) {
        let who = match self.app {
            Some(app) => Front::App(app),
            None if self.top.id == Id::Lock || !sys.is_open(Lock::Device) => Front::Locked,
            None => Front::Home,
        };
        self.usage.count(now, who, &sys.battery(), sys.on_usb());
    }

    /// A program that was deleted since has no name in the switcher.
    fn forget_gone(&mut self, sys: &dyn System) {
        let mut kept = 0;
        for i in 0..self.recents {
            let mut r = self.recent[i];
            if is_lost(sys, r.entry.id, r.entry.arg) {
                // Nor does the name of what was deleted stand there any more.
                r.place = Str::new();
            }
            if launcher::program(r.app).is_none_or(|id| sys.program_by(id).is_some()) {
                self.recent[kept] = r;
                kept += 1;
            }
        }
        self.recents = kept;
    }

    /// Puts the app that is open at the front of the switcher.
    fn remember(&mut self, sys: &mut dyn System, now: u64) {
        let Some(app) = launcher::app_of(self.top.id, self.top.arg) else { return };
        let mut cx = cx!(self, sys, now, self.top.opened, false);
        let place = self.top.screen.get().place(&mut cx);
        let entry = Entry { id: self.top.id, arg: self.top.arg, resume: self.top.screen.get().save() };
        let known = self.recent.iter().take(self.recents).position(|r| r.app == app);
        let last = known.unwrap_or(self.recents.min(RECENT - 1));
        self.recents = self.recents.max(last + 1);
        self.recent.copy_within(..last, 1);
        self.recent[0] = Recent { app, place, entry };
    }

    /// The part of the screen, and the number of the picture, to draw in
    /// grey levels once nothing moves and nothing lies over it.
    #[must_use]
    pub fn grey_area(&self) -> Option<(hand_ui::Rect, usize)> {
        let clear = self.is_clear() && self.toast.is_none() && self.banner.is_none();
        self.top.screen.get().grey_area().filter(|_| clear)
    }

    fn back(&mut self, sys: &mut dyn System, now: u64) {
        self.dirty = true;
        if self.sheet.take().is_some() {
            return;
        }
        // What is open to nobody yet stays where it is.
        let closed = !sys.is_open(Lock::Device);
        if closed && self.stack.last().is_none_or(|e| !is_open_to_all(sys, e.id, e.arg)) {
            if self.top.id != Id::Lock {
                self.enter(sys, Id::Lock, 0, None, now);
            }
            return;
        }
        // A contact's editor lies over its card: with the contact both go.
        while self.stack.last().is_some_and(|e| is_gone(sys, e.id, e.arg)) {
            self.stack.pop();
        }
        if let Some(e) = self.stack.pop() {
            let waits = self.behind_pin.take();
            self.enter(sys, e.id, e.arg, Some(e.resume), now);
            // Back from the page of the recovery code is still the PIN.
            if self.top.id == Id::Pin {
                self.behind_pin = waits;
            } else if let Some(gone) = waits.filter(|_| sys.is_open(Lock::Notes)) {
                self.bring_back(sys, gone, now);
            }
        } else if self.top.id != Id::Launcher {
            self.enter(sys, Id::Launcher, 0, None, now);
        }
    }

    /// Something wanted to open that is behind the lock.
    fn stay_locked(&mut self, sys: &mut dyn System, now: u64) {
        if !is_open_to_all(sys, self.top.id, self.top.arg) {
            self.enter(sys, Id::Lock, 0, None, now);
        }
    }

    fn home(&mut self, sys: &mut dyn System, now: u64) {
        if self.is_barred(sys, Id::Launcher, 0) {
            return self.stay_locked(sys, now);
        }
        while let Some(e) = self.stack.pop() {
            drop_blank(sys, e.id, e.arg);
        }
        self.sheet = None;
        self.enter(sys, Id::Launcher, 0, None, now);
    }

    fn enter(&mut self, sys: &mut dyn System, id: Id, arg: u32, from: Option<Resume>, now: u64) {
        // During a call this is what the owner wants of the telephone.
        let id = if id == Id::Phone && phone::call(sys).is_some() { Id::InCall } else { id };
        // The last door: whoever comes here has not asked, or not well.
        let (id, arg, from) = match sys.is_open(Lock::Device) || is_open_to_all(sys, id, arg) {
            true => (id, arg, from),
            false => (Id::Lock, 0, None),
        };
        let by_touch = self.top.ui.by_touch();
        self.measure(sys, now);
        self.leave(sys, now);
        let old = (self.top.id, self.top.arg);
        if old != (id, arg) && !self.stack.has(old.0, old.1) && drop_blank(sys, old.0, old.1) {
            // The switcher leads to the list then.
            let up = launcher::app_of(old.0, old.1).and_then(launcher::screen).unwrap_or((Id::Launcher, 0));
            self.top =
                Layer { screen: AppScreen::create(up.0), ui: UiState::new(by_touch), id: up.0, arg: up.1, opened: now };
        }
        self.remember(sys, now);
        if !matches!(id, Id::Pin | Id::Recover) {
            self.behind_pin = None;
        }
        if id == Id::Lock {
            self.close_all();
            (self.toast, self.lock_ms) = (None, None);
            self.forget_secrets();
        }
        self.app = launcher::app_of(id, arg);
        self.top = Layer { screen: AppScreen::create(id), ui: UiState::new(by_touch), id, arg, opened: now };
        let mut cx = cx!(self, sys, now, now, false);
        let s = self.top.screen.get_mut();
        s.open(&mut cx, arg);
        if let Some(r) = from {
            s.restore(&mut cx, &r);
        }
        self.dirty = true;
        self.grant(sys, now);
        self.ask_zone(sys, now);
    }

    /// Asks once for the time zone, at Home, as soon as the clock is right, and
    /// which time is right if servers contradict the clock.
    fn ask_zone(&mut self, sys: &mut dyn System, now: u64) {
        if self.top.id == Id::Launcher
            && self.is_clear()
            && sys.knows_time()
            && zones::is_open(sys.pref(Pref::Zone))
            && !self.is_barred(sys, Id::Zone, 0)
        {
            self.go(sys, Id::Zone, FIRST_TIME, now);
        }
        if self.top.id == Id::Launcher
            && self.is_clear()
            && !self.is_locked(sys)
            && let Some(other) = sys.other_time()
        {
            let s = self.strings;
            let [a, b, c] = s.which_time_ask;
            let words = |t| self.date_and_time(sys, t);
            let body = text!("{a}{}{b}{}{c}", words(&other), words(&sys.now()));
            let q = Question { id: OTHER_TIME, head: s.which_time, body, icon: Some(&icons::ALERT), yes: s.take_time };
            self.open_over(Modal::Question(q, None), now);
        }
    }

    // -- drawing --------------------------------------------------------------

    /// Whether the page is one that no key and no title leads away from.
    pub(crate) fn is_alone(&self) -> bool {
        self.active().screen.get().is_alone()
    }

    /// Whether another page than the launcher has opened the present one.
    fn came_from(&self) -> bool {
        self.stack.last().is_some_and(|e| !matches!(e.id, Id::Launcher | Id::Lock))
    }

    fn status(&self, sys: &dyn System) -> Status {
        use hand_ui::keys::Sticky::{Locked, Off, Once};
        let b = sys.battery();
        let on = |r| sys.radio(r).on == Some(true);
        let mut s = Status {
            clock: if sys.knows_time() {
                figures(u16::try_from(sys.now().minutes()).unwrap_or(0), sys.pref(Pref::Hours24) != 0)
            } else {
                self.strings.no_time.into()
            },
            percent: b.percent,
            charging: b.charging,
            came_from: self.came_from(),
            movement: movement(sys),
            large: large(sys),
            ..Status::default()
        };
        let all = [
            (unread(sys) > 0, &icons::STATUS_MESSAGE),
            (sys.trip().is_some_and(|t| !t.paused), &icons::STATUS_TRACK),
            (sys.recording().is_some_and(|r| !r.paused), &icons::STATUS_RECORD),
            (sys.on_usb(), &icons::STATUS_USB),
            (phone::is_there(sys) && on(Radio::Cellular), signal_bars(sys.cell_bars())),
            (on(Radio::Gps), &icons::STATUS_GPS),
            (on(Radio::Mesh), &icons::STATUS_MESH),
            (on(Radio::Wifi), &icons::STATUS_WIFI),
            (on(Radio::Bluetooth), &icons::STATUS_BLUETOOTH),
            (sys.flag(Flag::Silent), &icons::STATUS_MUTE),
        ];
        for (slot, (_, im)) in s.icons.iter_mut().zip(all.iter().filter(|a| a.0)) {
            *slot = Some(im);
        }
        s.sign = match (self.keyboard.alt(), self.keyboard.shift(), self.keyboard.ctrl()) {
            _ if self.keyboard.sym() => Some("sym"),
            _ if self.keyboard.moves_caret() => Some("←→"),
            _ if self.keyboard.signs(self.mode()) => Some("{ }"),
            (Locked, ..) if hand_ui::keys::typing(self.mode()) => Some("123"),
            (Locked, ..) => Some("←→"),
            (Once, ..) => Some("alt"),
            (_, Locked, _) => Some("⇧⇧"),
            (_, Once, _) => Some("⇧"),
            (_, _, Once | Locked) => Some("ctrl"),
            (Off, Off, Off) => None,
        };
        s
    }

    /// Draws what stays on the panel while the device is off, in place of
    /// everything else.
    pub fn draw_off(&self, surface: &mut dyn Surface) {
        let mut c = Canvas::new(surface);
        c.fill(SCREEN, hand_ui::Ink::White);
        crate::screens::boot::draw_off(&mut c, self.strings);
    }

    /// Draws everything.
    pub fn draw(&mut self, sys: &mut dyn System, surface: &mut dyn Surface, now: u64) {
        self.strings = sys.words();
        let status = self.status(sys);
        let ctrl = self.keyboard.ctrl() != hand_ui::keys::Sticky::Off;
        self.wake = None;
        Canvas::new(surface).fill(SCREEN, hand_ui::Ink::White);
        if let Some((letters, secrets)) = self.speak.take() {
            surface.tell(Told::Speak { letters, secrets });
        }
        let (sheet, over) = (self.sheet.is_some(), self.over.is_some());
        let (wide, turned) = (self.top.screen.get().is_sideways(), self.is_turned());
        for (layer, covered, turned) in
            [(Some(&mut self.top), sheet || over, wide), (self.sheet.as_mut(), over, turned)]
        {
            let Some(layer) = layer else { continue };
            layer.ui.covered = covered;
            surface.tell(Told::Layer(layer.opened));
            let mut cx = cx!(self, sys, now, layer.opened, ctrl, None);
            let mut wake = None;
            // To know before what has room beside each other: see `BarPlan`.
            if status.large || *self.strings != EN {
                let ui = Ui::rehearse(&mut layer.ui, &status, now);
                let mut ui = if turned { ui.sideways() } else { ui };
                layer.screen.get_mut().view(&mut ui, &mut cx);
                ui.finish();
            }
            on_side(surface, turned, |s| {
                let ui = Ui::draw(&mut layer.ui, &status, s, now);
                let mut ui = if turned { ui.sideways() } else { ui };
                layer.screen.get_mut().view(&mut ui, &mut cx);
                wake = ui.finish().wake;
            });
            self.wake = min(self.wake, wake);
        }
        // Drawing must not have consequences.
        self.wishes = Wishes::default();
        if let Some(o) = &mut self.over {
            let mut wake = None;
            surface.tell(Told::Layer(o.opened));
            on_side(surface, turned, |s| {
                let ui = Ui::draw(&mut o.ui, &status, s, now);
                let mut ui = if turned { ui.sideways() } else { ui };
                Self::over_view(&mut ui, &mut o.modal, o.opened, self.strings);
                wake = ui.finish().wake;
            });
            self.wake = min(self.wake, wake);
        }
        if let Some(t) = &self.toast {
            surface.tell(Told::News);
            on_side(surface, turned, |s| hand_ui::draw_toast(&mut Canvas::new(s).sized(status.large), &t.text, t.said));
        }
        if let Some(News { banner: b, opened, .. }) = self.banner.as_ref().filter(|_| !self.hides_banner(sys)) {
            let lag = if status.movement == Movement::Full { lag(now, *opened, BANNER_H) } else { 0 };
            if lag > 0 {
                self.wake = min(self.wake, Some(now + motion::FRAME));
            }
            surface.tell(Told::News);
            b.draw(&mut Canvas::new(surface).sized(status.large), lag);
        }
        if sys.flag(Flag::Night) {
            Canvas::new(surface).invert(hand_ui::Rect::new(0, 0, screen::WIDTH, screen::HEIGHT));
        }
    }
}

/// An event pass, for a layer that may lie on its side.
fn event<'a>(st: &'a mut UiState, status: &'a Status, input: Input, now: u64, turned: bool) -> Ui<'a> {
    match input {
        Input::Touch(g) if turned => Ui::event(st, status, Input::Touch(g.turned(SCREEN.h)), now).sideways(),
        input if turned => Ui::event(st, status, input, now).sideways(),
        input => Ui::event(st, status, input, now),
    }
}

/// The page of an entry that is deleted.
fn is_gone(sys: &dyn System, id: Id, arg: u32) -> bool {
    // A private one that is locked is still there.
    record_of(id).is_some_and(|what| sys.is_private(what, arg).is_none())
}

/// The same for all that the switcher may lead to, also what its page deals with
/// itself while it is open.
fn is_lost(sys: &dyn System, id: Id, arg: u32) -> bool {
    let no_program = || sys.program_by(arg).is_none();
    match id {
        Id::Conversation => sys.chat(arg).is_none(),
        Id::Letter | Id::LetterPicture => sys.letter_chat(arg).and_then(|c| sys.chat(c)).is_none(),
        Id::Channel => sys.channel_by_id(arg).is_none(),
        Id::MeshNode => sys.way(arg).is_none(),
        Id::WakeEdit => (0..).map_while(|i| sys.wake(i)).all(|w| w.id != arg),
        Id::Secret => sys.is_open(Lock::Vault) && sys.secret_by_id(arg).is_none(),
        Id::HostEdit => arg > 0 && sys.host_form(arg as usize - 1).is_none(),
        Id::RenameProject | Id::Versions | Id::Code | Id::GoTo | Id::Output | Id::AppPage | Id::AppAccess => {
            no_program()
        }
        _ => is_gone(sys, id, arg),
    }
}

/// What kind of record this is the page of.
fn record_of(id: Id) -> Option<Record> {
    Some(match id {
        Id::NoteEdit => Record::Note,
        Id::EventEdit | Id::EventRepeat => Record::Event,
        Id::TaskEdit | Id::TaskRepeat => Record::Task,
        Id::ContactCard | Id::ContactEdit | Id::ContactShare => Record::Contact,
        _ => return None,
    })
}

/// Nothing was entered into what this screen was opened for with New: then
/// nothing stays of it. Whether that was so.
fn drop_blank(sys: &mut dyn System, id: Id, arg: u32) -> bool {
    matches!(id, Id::EventEdit | Id::ContactEdit | Id::TaskEdit | Id::NoteEdit) && sys.drop_blank(arg)
}

/// Draws on the surface as it is, or turned.
fn on_side(surface: &mut dyn Surface, turned: bool, draw: impl FnOnce(&mut dyn Surface)) {
    if turned { draw(&mut Sideways::new(surface)) } else { draw(surface) }
}

enum Answer {
    Menu(MenuEvent),
    Yes,
    Close,
    Symbol(Symbol),
}
