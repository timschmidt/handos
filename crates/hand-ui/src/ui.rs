//! One pass over a screen.
//!
//! A screen is described by one function that calls widgets in turn. The same
//! function runs for two purposes: to handle an event, when the canvas draws
//! nothing and the first widget that wants the event takes it, and to draw.
//! So what is seen and what can be touched never drift apart, and no widget
//! needs to be stored.
//!
//! What must outlive a pass (focus, the finger's place) is in a [`UiState`]
//! that belongs to the screen. Widgets are numbered in the order of the
//! calls; a screen that adds or removes widgets does so at the end, or
//! accepts that the focus is lost.

use crate::canvas::Canvas;
use crate::geom::{Point, Rect};
use crate::keys::{Key, Mode, Press};
use crate::string::Str;
use crate::tokens::{layout, motion, screen, touch};
use crate::tools::{Refused, TextTools};
use crate::touch::{Dir, Gesture};
use crate::widgets::{Size, Status};
use crate::{Surface, Told, keys};

/// The whole screen.
pub const SCREEN: Rect = Rect::new(0, 0, screen::WIDTH, screen::HEIGHT);
/// Between the title bar and the command bar.
pub const CONTENT: Rect = Rect::new(0, layout::TITLE_BAR, screen::WIDTH, layout::CONTENT);
/// First row of the command bar.
pub const BAR_TOP: i32 = screen::HEIGHT - layout::COMMAND_BAR;

/// A finger that has gone this far turns a page.
const TURN: i32 = layout::ROW / 2;

/// How much moves on the screen. On this panel each picture is seen as a
/// flicker of its own, and costs current.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Movement {
    /// All that a finger pulls follows it; sheets slide.
    #[default]
    Full,
    /// The same with half the pictures, and nothing slides.
    Half,
    /// Whole pages, when the finger lifts.
    Pages,
}

/// Something the owner did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Input {
    Key(Press),
    Touch(Gesture),
}

/// What a widget asks of whoever runs the screens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Back,
    Menu,
    /// The same by a hold on a row, which is silent where there is none.
    RowMenu,
    /// The list of recent apps.
    Switcher,
    QuickPanel,
}

/// What a text has to tell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextNews {
    /// A hold ended on it: offer copy, cut, paste and undo.
    Menu,
    Copied,
    NothingSelected,
    NothingToUndo,
    Refused(Refused),
}

/// A finger on the screen, for the inverted look of what it presses.
#[derive(Clone, Copy, Debug)]
struct Finger {
    at: Point,
    since: u64,
    up: bool,
}

/// What a screen remembers between passes.
#[derive(Clone, Copy, Debug, Default)]
pub struct UiState {
    focus: Option<u16>,
    /// Where the focused widget was in the last pass.
    at: Rect,
    /// Something had the focus before: [`Ui::autofocus`] no longer applies.
    settled: bool,
    /// The last event was a touch. The focus is kept but not shown until a
    /// key is pressed: who points does not need to know what Enter would do.
    by_touch: bool,
    mode: Mode,
    /// The focused widget uses Enter itself; the default button must not.
    enter: bool,
    finger: Option<Finger>,
    /// Something lies over this screen: nothing on it blinks.
    pub covered: bool,
    /// How far a finger has pulled what does not follow it.
    pull: (i32, i32),
    /// Last time the caret moved: it blinks from then on, for a while.
    pub(crate) caret_since: u64,
    /// Backspace took something out of a field at this time.
    pub(crate) erased: Option<u64>,
    pub(crate) bar: BarPlan,
}

/// Which size the words of the command bar have. Its items come one after the
/// other, so what there is room for is known only once all were there: each
/// pass leaves it to the next one.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BarPlan {
    /// The widths of each item, normal and large.
    need: [(i32, i32); BarPlan::MOST],
    count: usize,
    large: [bool; BarPlan::MOST],
    /// Not even the normal ones have room beside each other.
    is_small: bool,
}

impl BarPlan {
    const MOST: usize = 6;

    pub fn begin(&mut self) {
        self.count = 0;
    }

    /// The next item and its size in this pass. `large`: if that is wanted.
    pub fn next(&mut self, normal: i32, large: Option<i32>) -> Size {
        let i = self.count;
        self.count += 1;
        if let Some(n) = self.need.get_mut(i) {
            *n = (normal, large.unwrap_or(normal));
        }
        match self.large.get(i) {
            _ if self.is_small => Size::Small,
            Some(true) if large.is_some() => Size::Large,
            _ => Size::Normal,
        }
    }

    /// The first ones first, as far as all still stand beside each other.
    fn settle(&mut self) {
        let all = &self.need[..self.count.min(Self::MOST)];
        let mut free = screen::WIDTH - 7 - all.iter().map(|n| n.0 + 5).sum::<i32>();
        for (on, (normal, large)) in self.large.iter_mut().zip(all) {
            *on = large - normal <= free;
            free -= if *on { large - normal } else { 0 };
        }
        self.is_small = free < 0;
    }
}

impl UiState {
    /// For a screen that a touch or a key opened; see [`Ui::focus_shown`].
    #[must_use]
    pub fn new(by_touch: bool) -> Self {
        Self { by_touch, ..Self::default() }
    }

    /// True if the last event was a touch: the focus is not shown.
    #[must_use]
    pub fn by_touch(&self) -> bool {
        self.by_touch
    }

    /// What the keyboard should produce now.
    #[must_use]
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Lets the next [`Ui::autofocus`] apply again.
    pub fn unfocus(&mut self) {
        (self.focus, self.settled) = (None, false);
    }

    fn note(&mut self, g: Gesture, now: u64) {
        match g {
            Gesture::Down(at) => {
                self.finger = Some(Finger { at, since: now, up: false });
                self.pull = (0, 0);
            }
            Gesture::Tap(_) => {
                if let Some(f) = &mut self.finger {
                    f.up = true;
                }
            }
            Gesture::Hold(_) => {}
            _ => self.finger = None,
        }
    }
}

/// What a pass left over.
#[derive(Clone, Copy, Debug, Default)]
pub struct Done {
    pub request: Option<Request>,
    /// The event, if no widget took it.
    pub unused: Option<Input>,
    /// When the screen has to be drawn again without an event.
    pub wake: Option<u64>,
    /// A sentence to show in a toast: why something is disabled.
    pub say: Option<Str<48>>,
    pub text: Option<TextNews>,
}

/// What happened to a widget.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Response {
    /// Tapped, or Enter while it had the focus.
    pub clicked: bool,
    /// Held for the hold time.
    pub held: bool,
    pub focused: bool,
    /// Draw it black: a finger is on it, or it has the focus and keys are in
    /// use.
    pub lit: bool,
}

/// Who made the page that is shown. Its title bar says so, in a place that no
/// app draws on.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Maker {
    /// A black tab.
    #[default]
    HandOs,
    /// The owner, on this device: a black tab with a diamond.
    Owner,
    /// Somebody else: a white tab with a person. A screen reader says these
    /// words before the name.
    Other(&'static str),
}

/// The candidate for the next focus while an arrow key looks for one.
#[derive(Clone, Copy)]
struct Best {
    score: i32,
    id: u16,
    at: Rect,
}

/// One pass: a canvas, and at most one event.
pub struct Ui<'a> {
    /// The canvas. It draws nothing while an event is handled.
    pub c: Canvas<'a>,
    /// Milliseconds since start.
    pub now: u64,
    pub status: &'a Status,
    pub(crate) tools: Option<&'a mut TextTools>,
    pub(crate) st: &'a mut UiState,
    input: Option<Input>,
    done: Done,
    count: u16,
    best: Option<Best>,
    /// The next widget takes the focus if nothing ever had it.
    auto: bool,
    seen: bool,
    mode: Mode,
    enter: bool,
    drawing: bool,
    /// In place of the keyboard's sign in the title bar.
    pub(crate) sign: Option<&'static str>,
    /// Whose page it is, as the title bar shows.
    pub(crate) maker: Maker,
    /// Width and height that sheets and menus are laid out for.
    size: (i32, i32),
    /// The row of tabs of this pass.
    pub(crate) tabs: Option<(u16, Rect)>,
}

impl<'a> Ui<'a> {
    fn new(c: Canvas<'a>, st: &'a mut UiState, status: &'a Status, input: Option<Input>, now: u64) -> Self {
        let drawing = input.is_none();
        Self {
            c: c.sized(status.large),
            now,
            status,
            tools: None,
            st,
            input,
            done: Done::default(),
            count: 0,
            best: None,
            auto: false,
            seen: false,
            mode: Mode::Keys,
            enter: false,
            drawing,
            sign: None,
            maker: Maker::HandOs,
            size: (screen::WIDTH, screen::HEIGHT),
            tabs: None,
        }
    }

    /// A pass that handles `input`.
    pub fn event(st: &'a mut UiState, status: &'a Status, input: Input, now: u64) -> Self {
        st.by_touch = matches!(input, Input::Touch(_));
        if let Input::Touch(g) = input {
            st.note(g, now);
        }
        Self::new(Canvas::blank(), st, status, Some(input), now)
    }

    /// A pass that draws.
    pub fn draw(st: &'a mut UiState, status: &'a Status, surface: &'a mut dyn Surface, now: u64) -> Self {
        Self::new(Canvas::new(surface), st, status, None, now)
    }

    /// A pass that draws nowhere, before the one that does: large words in the
    /// command bar need to know what stands beside them.
    pub fn rehearse(st: &'a mut UiState, status: &'a Status, now: u64) -> Self {
        Self::new(Canvas::blank(), st, status, None, now)
    }

    /// Lends the clipboard and the undo steps. Without them a text only
    /// takes keys.
    #[must_use]
    pub fn with_tools(mut self, tools: &'a mut TextTools) -> Self {
        self.tools = Some(tools);
        self
    }

    /// For a screen held sideways: what lies over it is laid out 320 wide and
    /// 240 high. The caller turns the surface with
    /// [`Sideways`](crate::Sideways), and gestures with [`Gesture::turned`].
    #[must_use]
    pub fn sideways(mut self) -> Self {
        self.size = (screen::HEIGHT, screen::WIDTH);
        self
    }

    /// The whole screen as this pass sees it.
    #[must_use]
    pub fn screen(&self) -> Rect {
        Rect::new(0, 0, self.size.0, self.size.1)
    }

    /// First row of the command bar.
    pub(crate) fn bar_top(&self) -> i32 {
        self.size.1 - layout::COMMAND_BAR
    }

    /// The same pass for a part with a state of its own, such as the page of
    /// a program that has its own way of keeping the focus. What it leaves
    /// over comes back to this pass.
    pub fn nested<R>(&mut self, st: &mut UiState, f: impl FnOnce(&mut Ui<'_>) -> R) -> R {
        if let Some(input) = self.input {
            st.by_touch = matches!(input, Input::Touch(_));
            if let Input::Touch(g) = input {
                st.note(g, self.now);
            }
        }
        let mut ui = Ui::new(self.c.lend(), st, self.status, self.input, self.now);
        // An event that somebody took already is still an event.
        (ui.drawing, ui.size, ui.maker) = (self.drawing, self.size, self.maker);
        ui.tools = self.tools.as_deref_mut();
        let out = f(&mut ui);
        let done = ui.finish();
        self.mode = st.mode;
        self.input = done.unused;
        self.done.request = done.request.or(self.done.request);
        self.done.say = done.say.or(self.done.say);
        self.done.text = done.text.or(self.done.text);
        if let Some(at) = done.wake {
            self.wake_at(at);
        }
        out
    }

    /// Ends the pass.
    pub fn finish(mut self) -> Done {
        if let (Some(b), Some(_)) = (self.best, self.arrow_input()) {
            self.input = None;
            self.st.focus = Some(b.id);
            self.st.at = b.at;
            self.seen = true;
        }
        if !self.seen {
            self.st.focus = None;
        }
        self.st.bar.settle();
        self.st.mode = self.mode;
        if self.st.enter != self.enter && self.drawing {
            // The default button was drawn as it was before.
            self.wake_at(self.now);
        }
        self.st.enter = self.enter;
        self.done.unused = self.input;
        self.done
    }

    /// Says whose page this is; without it, it is one of HandOS. Before the
    /// title.
    pub fn made_by(&mut self, maker: Maker) {
        self.maker = maker;
    }

    /// Shows `sign` in the title bar, where a modifier of the keyboard has its
    /// place: for a sheet that such a key opened. Before the title.
    pub fn sign(&mut self, sign: &'static str) {
        self.sign = Some(sign);
    }

    /// True in a drawing pass.
    #[must_use]
    pub fn drawing(&self) -> bool {
        self.drawing
    }

    /// Something lies over this screen: what moves by itself waits.
    #[must_use]
    pub fn is_covered(&self) -> bool {
        self.st.covered
    }

    /// Asks to be drawn again at `at`.
    pub fn wake_at(&mut self, at: u64) {
        self.done.wake = Some(self.done.wake.map_or(at, |w| w.min(at)));
    }

    pub fn request(&mut self, r: Request) {
        self.done.request = Some(r);
    }

    /// Takes back a request that this pass made: for a page that has its own
    /// idea of Back or of a menu.
    pub fn withdraw(&mut self, r: Request) -> bool {
        self.done.request.take_if(|q| *q == r).is_some()
    }

    /// Puts a text on the clipboard, and says so.
    pub fn copy(&mut self, text: &str) {
        let Some(t) = self.tools.as_deref_mut() else { return };
        let news = t.copy(text).map_or_else(TextNews::Refused, |()| TextNews::Copied);
        self.text_news(news);
    }

    /// Opens the menu with Copy, Cut and Paste, for a text that edits itself.
    pub fn text_menu(&mut self) {
        self.text_news(TextNews::Menu);
    }

    pub(crate) fn text_news(&mut self, n: TextNews) {
        self.done.text = Some(n);
    }

    /// The clipboard, for a text that edits itself. Empty without tools.
    #[must_use]
    pub fn clip(&self) -> &str {
        self.tools.as_deref().map_or("", |t| &t.clip)
    }

    /// Shows a short sentence in a toast.
    pub fn say(&mut self, s: &str) {
        self.done.say = Some(s.into());
    }

    // -- the event ------------------------------------------------------------

    /// The event, if nobody took it yet.
    #[must_use]
    pub fn input(&self) -> Option<Input> {
        self.input
    }

    /// The event is dealt with; nobody else gets it.
    pub fn take(&mut self) {
        self.input = None;
    }

    /// The key press, if that is the event and nobody took it.
    #[must_use]
    pub fn press(&self) -> Option<Press> {
        match self.input {
            Some(Input::Key(p)) => Some(p),
            _ => None,
        }
    }

    /// Takes the event if it is the key `k`. What goes back with Backspace
    /// does so with [`Key::Leave`] too.
    pub fn key(&mut self, k: Key) -> bool {
        let hit = self.press().is_some_and(|p| p.key == k || (p.key == Key::Leave && k == Key::Backspace));
        if hit {
            self.take();
        }
        hit
    }

    /// Takes a typed character, for look-up in lists.
    pub fn typed(&mut self) -> Option<char> {
        let Some(Press { key: Key::Char(c), .. }) = self.press() else { return None };
        self.take();
        Some(c)
    }

    /// Takes the event if it is this letter and nothing is being typed.
    /// Call it after the widgets, so that a focused field comes first.
    pub fn shortcut(&mut self, letter: char) -> bool {
        let hit = !crate::keys::typing(self.mode)
            && matches!(self.press(), Some(Press { key: Key::Char(c), .. }) if c.eq_ignore_ascii_case(&letter));
        if hit {
            self.take();
        }
        hit
    }

    /// The gesture, if that is the event and it began in `area`. The caller
    /// calls [`Ui::take`] if it uses it.
    #[must_use]
    pub fn gesture(&self, area: Rect) -> Option<Gesture> {
        let Some(Input::Touch(g)) = self.input else { return None };
        let start = match g {
            Gesture::Down(p) | Gesture::Tap(p) | Gesture::Hold(p) | Gesture::Lift(p) => p,
            Gesture::Drag { from, .. } | Gesture::Drop { from, .. } => from,
            Gesture::Pinch { at, .. } => at,
            Gesture::Cancel | Gesture::PinchEnd => return None,
        };
        area.contains(start).then_some(g)
    }

    /// Takes a quick movement across `area`: left for the next page, right
    /// for the previous one.
    pub fn swipe(&mut self, area: Rect) -> Option<Dir> {
        let Some(Gesture::Drop { swipe: Some(d), .. }) = self.gesture(area) else { return None };
        self.take();
        Some(d)
    }

    fn arrow_input(&self) -> Option<Dir> {
        match self.press()?.key {
            Key::Up => Some(Dir::Up),
            Key::Down => Some(Dir::Down),
            Key::Left => Some(Dir::Left),
            Key::Right => Some(Dir::Right),
            _ => None,
        }
    }

    /// An arrow to the side for which there is nothing on the page turns to
    /// the tab beside, so that nobody has to go up to the names first. Call it
    /// after the widgets, with the same `on` and the number of tabs. True when
    /// `on` changed; the names then have the focus.
    pub fn tabs_beside(&mut self, on: &mut usize, count: usize) -> bool {
        let to = match self.arrow_input() {
            Some(Dir::Left) => on.checked_sub(1),
            Some(Dir::Right) => Some(*on + 1).filter(|i| *i < count),
            _ => None,
        };
        // In a text the arrow is about the text, also at its end.
        let free = self.best.is_none() && !keys::typing(self.mode);
        let (Some(to), Some((id, at))) = (to.filter(|_| free), self.tabs) else { return false };
        self.take();
        (self.st.focus, self.st.at, self.seen) = (Some(id), at, true);
        *on = to;
        true
    }

    // -- focus ----------------------------------------------------------------

    /// The next widget has the focus when the screen opens. (It takes it in
    /// the first pass, so a screen is drawn before it gets events.)
    pub fn autofocus(&mut self) -> &mut Self {
        self.auto = !self.st.settled;
        self
    }

    /// Registers a widget that can have the focus, without a reaction to
    /// touch or Enter. Returns whether it has the focus.
    pub fn focusable(&mut self, at: Rect) -> bool {
        let id = self.count;
        self.count += 1;
        if core::mem::take(&mut self.auto) && !self.st.settled {
            self.st.focus = Some(id);
            self.caret_moved();
        }
        if self.st.focus == Some(id) {
            self.st.settled = true;
            self.st.at = at;
            self.seen = true;
            if self.focus_shown() {
                self.c.tell(at, Told::Focus);
            }
            return true;
        }
        if let Some(d) = self.arrow_input()
            && let Some(score) =
                if self.st.focus.is_some() { closeness(self.st.at, at, d) } else { Some(at.y * 256 + at.x) }
            && self.best.is_none_or(|b| score < b.score)
        {
            self.best = Some(Best { score, id, at });
        }
        false
    }

    /// The number that the next widget gets.
    pub(crate) fn count(&self) -> u16 {
        self.count
    }

    /// Nothing follows the finger; see [`Movement::Pages`].
    #[must_use]
    pub fn is_calm(&self) -> bool {
        self.status.movement == Movement::Pages
    }

    /// Sheets and lists slide to their place.
    #[must_use]
    pub fn slides(&self) -> bool {
        self.status.movement == Movement::Full
    }

    /// How far to move what lies in `area`, right and down, as a finger drags
    /// it. Where nothing follows the finger that is told once, when it lifts:
    /// the whole way, or `page` pixels up or down for what is read by pages.
    pub fn pulled(&mut self, area: Rect, page: Option<i32>) -> Option<(i32, i32)> {
        match self.gesture(area) {
            Some(Gesture::Drag { dx, dy, .. }) => {
                self.take();
                if !self.is_calm() {
                    return Some((dx, dy));
                }
                self.st.pull.0 += dx;
                self.st.pull.1 += dy;
                None
            }
            // Whoever ends something at this event still gets it.
            Some(Gesture::Drop { .. }) if self.is_calm() => {
                let (x, y) = core::mem::take(&mut self.st.pull);
                match page {
                    // A finger that came back, or went to the side, turns none.
                    Some(h) => (y.abs() >= TURN && y.abs() >= x.abs()).then_some((0, h * y.signum())),
                    None => ((x, y) != (0, 0)).then_some((x, y)),
                }
            }
            _ => None,
        }
    }

    /// False while the owner uses touch: draw no focus then, except in text.
    #[must_use]
    pub fn focus_shown(&self) -> bool {
        !self.st.by_touch
    }

    /// Gives the focus to the widget registered last.
    pub fn focus_here(&mut self) {
        self.st.focus = self.count.checked_sub(1);
        (self.st.settled, self.seen) = (true, true);
    }

    /// The page changed as a whole: the next [`Ui::autofocus`] applies again.
    pub fn refocus(&mut self) {
        self.st.unfocus();
    }

    /// The focused widget says what the keyboard should produce.
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// The focused widget uses Enter itself.
    pub fn claim_enter(&mut self) {
        self.enter = true;
    }

    /// True if Enter belongs to the default button.
    pub(crate) fn enter_is_free(&self) -> bool {
        !self.st.enter
    }

    /// Restarts the caret's blinking.
    pub(crate) fn caret_moved(&mut self) {
        self.st.caret_since = self.now;
    }

    /// Whether the caret shows now: it blinks for a while and then stays, so
    /// that the panel can sleep.
    pub(crate) fn caret_shown(&mut self) -> bool {
        let t = self.now.saturating_sub(self.st.caret_since);
        if self.st.covered || self.is_calm() || t >= motion::CARET_BLINK_FOR {
            return true;
        }
        let n = t / motion::CARET_BLINK;
        self.wake_at(self.st.caret_since + (n + 1) * motion::CARET_BLINK);
        n.is_multiple_of(2)
    }

    // -- touch ----------------------------------------------------------------

    /// The area that reacts for a control drawn at `r`: grown towards the
    /// smallest allowed target, by at most the token `slop`. Sideways it
    /// grows by half the usual gap only, so that neighbours do not overlap.
    #[must_use]
    pub fn reach(r: Rect) -> Rect {
        let grow = |len: i32, most: i32| ((touch::TARGET_MIN - len + 1) / 2).clamp(0, most);
        let (gx, gy) = (grow(r.w, layout::GAP / 2), grow(r.h, touch::SLOP));
        Rect::new(r.x - gx, r.y - gy, r.w + 2 * gx, r.h + 2 * gy)
    }

    /// Reacts to touch in exactly `area`, without taking part in the focus.
    pub fn touched(&mut self, area: Rect) -> Response {
        let mut r = Response { lit: self.pressed(area), ..Response::default() };
        match self.gesture(area) {
            Some(Gesture::Tap(_)) => r.clicked = true,
            Some(Gesture::Hold(_)) => r.held = true,
            _ => return r,
        }
        self.take();
        r
    }

    /// True while a finger is on `area`, and at least for two frames.
    fn pressed(&mut self, area: Rect) -> bool {
        let Some(f) = self.st.finger else { return false };
        let until = f.since + motion::PRESS;
        if !area.contains(f.at) || (f.up && self.now >= until) {
            return false;
        }
        if f.up {
            self.wake_at(until);
        }
        true
    }

    /// True while a finger is on the control drawn at `r`.
    pub(crate) fn touching(&mut self, r: Rect) -> bool {
        self.pressed(Self::reach(r))
    }

    /// The row of a list in `area` that a finger is on.
    pub(crate) fn finger_row(&mut self, area: Rect, top: i32, row_h: i32) -> Option<i32> {
        let at = self.st.finger?.at;
        self.pressed(area).then(|| (at.y - area.y + top) / row_h)
    }

    /// A widget at `r` that is clicked by touch, or by Enter with the focus.
    /// Build your own controls on this.
    pub fn target(&mut self, r: Rect) -> Response {
        self.target_in(r, Self::reach(r))
    }

    /// [`Ui::target`] with its own touch area.
    pub fn target_in(&mut self, r: Rect, area: Rect) -> Response {
        let focused = self.focusable(r);
        let mut out = self.touched(area);
        out.focused = focused;
        out.lit |= focused && self.focus_shown();
        if focused {
            self.claim_enter();
            out.clicked |= self.key(Key::Enter);
        }
        out
    }

    // -- drawing --------------------------------------------------------------

    /// Runs a part of the screen with everything outside `r` cut off.
    pub fn clipped<R>(&mut self, r: Rect, f: impl FnOnce(&mut Self) -> R) -> R {
        let old = self.c.set_clip(r);
        let out = f(self);
        self.c.restore_clip(old);
        out
    }
}

impl From<keys::Key> for Input {
    fn from(k: keys::Key) -> Self {
        Input::Key(k.into())
    }
}

/// How well `to` suits a step in direction `d` from `from`; smaller is
/// better, `None` if it does not lie that way.
fn closeness(from: Rect, to: Rect, d: Dir) -> Option<i32> {
    let turn = |r: Rect| if matches!(d, Dir::Left | Dir::Right) { Rect::new(r.y, r.x, r.h, r.w) } else { r };
    let (f, t) = (turn(from), turn(to));
    // Now the step goes along y.
    let (step, ahead) = match d {
        Dir::Down | Dir::Right => (t.y - f.bottom(), t.centre().y - f.centre().y),
        Dir::Up | Dir::Left => (f.y - t.bottom(), f.centre().y - t.centre().y),
    };
    // Something that overlaps by more than half is beside, not ahead.
    if ahead <= 0 || step < -(f.h.min(t.h) / 2) {
        return None;
    }
    // Pixels sideways until the two would share a line.
    let beside = (t.x - f.right() + 1).max(f.x - t.right() + 1).max(0);
    let off = (t.centre().x - f.centre().x).abs();
    // Sideways, only what shares the row counts at all.
    if matches!(d, Dir::Left | Dir::Right) && beside > 0 {
        return None;
    }
    Some(step.max(0) * 8 + beside * 32 + off)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRID: [Rect; 6] = [
        Rect::new(0, 0, 60, 60),
        Rect::new(60, 0, 60, 60),
        Rect::new(120, 0, 60, 60),
        Rect::new(0, 60, 60, 60),
        Rect::new(60, 60, 60, 60),
        Rect::new(8, 290, 40, 26),
    ];

    fn grid(mut ui: Ui<'_>) -> Done {
        for (i, r) in GRID.iter().enumerate() {
            if i == 1 {
                ui.autofocus();
            }
            ui.target(*r);
        }
        ui.finish()
    }

    fn step(st: &mut UiState, k: Key) -> Done {
        grid(Ui::event(st, &Status::default(), k.into(), 0))
    }

    #[test]
    fn a_change_of_who_has_enter_is_drawn() {
        let mut st = UiState::default();
        let mut surface = [0; crate::WORDS];
        let wakes = [true, true, false, false].map(|claims| {
            let (status, mut panel) = (Status::default(), crate::Panel(&mut surface));
            let mut ui = Ui::draw(&mut st, &status, &mut panel, 7);
            if claims {
                ui.claim_enter();
            }
            ui.finish().wake
        });
        assert_eq!(wakes, [Some(7), None, Some(7), None]);
    }

    #[test]
    fn arrows_walk_a_grid_by_position() {
        let mut st = UiState::default();
        grid(Ui::draw(&mut st, &Status::default(), &mut crate::Panel(&mut [0; crate::WORDS]), 0));
        assert_eq!(st.focus, Some(1));
        for (k, want) in [
            (Key::Right, 2),
            (Key::Left, 1),
            (Key::Left, 0),
            (Key::Left, 0),
            (Key::Down, 3),
            (Key::Right, 4),
            (Key::Right, 4),
            (Key::Down, 5),
            (Key::Up, 3),
            (Key::Up, 0),
        ] {
            step(&mut st, k);
            assert_eq!(st.focus, Some(want), "{k:?}");
        }
        // Nothing lies that way: the event is left for others.
        assert!(step(&mut st, Key::Up).unused.is_some());
    }

    #[test]
    fn a_tap_clicks_one_widget_and_shows_for_two_frames() {
        let (mut st, status) = (UiState::default(), Status::default());
        let at = Point::new(59, 30);
        _ = Ui::event(&mut st, &status, Input::Touch(Gesture::Down(at)), 100).finish();
        let mut ui = Ui::event(&mut st, &status, Input::Touch(Gesture::Tap(at)), 110);
        assert!(ui.target(GRID[0]).clicked);
        assert!(!ui.target(GRID[1]).clicked);
        assert!(ui.finish().unused.is_none());
        for (now, want) in [(120, true), (165, true), (166, false)] {
            let mut words = [0; crate::WORDS];
            let mut p = crate::Panel(&mut words);
            let mut ui = Ui::draw(&mut st, &status, &mut p, now);
            assert_eq!(ui.target(GRID[0]).lit, want);
            assert_eq!(ui.finish().wake, want.then_some(166));
        }
    }

    #[test]
    fn targets_reach_the_minimum_without_overlap() {
        assert_eq!(Ui::reach(Rect::new(6, 291, 60, 26)), Rect::new(6, 287, 60, 34));
        assert_eq!(Ui::reach(Rect::new(100, 100, 13, 13)), Rect::new(98, 94, 17, 25));
    }
}
