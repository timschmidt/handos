//! `93d-hardware-test` and its steps: one part after the other, and what was
//! found. A part has passed when it has shown that it works, or the owner has
//! seen it; nothing passes because nothing was heard of it.

use super::Id;
use super::parts::{restore_list, save_list};
use crate::screen::{Cx, Nav, Resume, Screen};
use crate::services::{
    DateTime, Feature, Finding, Info, Moment, Part, Radio, Request, Sense, System, Test, Tested, Verdict,
};
use crate::strings::Strings;
use hand_ui::font::{SMALL, UI, UI_BOLD};
use hand_ui::tokens::layout::ROW_COMPACT;
use hand_ui::{
    BAR_TOP, Button, CONTENT, Canvas, Fill, Gesture, Ink, ListEvent, ListState, Point, Rect, Row, SCREEN, Str, Switch,
    Ui, draw_row, text,
};

/// Added to the argument of [`HardwareStep`]: the parts after it follow.
const ALL: u32 = 0x100;
/// Between two looks at what a part says.
const LOOK_MS: u64 = 300;
/// Hundredths of g along one side: more than a shaking hand makes.
const TURNED: u32 = 60;
const OLD_LOOKS: u8 = 4;

/// Whether anything here can test it.
fn is_there(sys: &dyn System, t: Test) -> bool {
    match t {
        Test::Keys | Test::Touch | Test::Display | Test::Battery | Test::Usb => true,
        Test::Bluetooth => sys.radio(Radio::Bluetooth).on.is_some(),
        Test::Sound => sys.has(Part::Audio),
        Test::Lights | Test::Microphone | Test::Card | Test::Motion | Test::Vibration => sys.finding(t).is_some(),
        Test::Wifi => sys.radio(Radio::Wifi).on.is_some(),
        Test::Gps => sys.radio(Radio::Gps).on.is_some() && sys.finding(t).is_some(),
        Test::Mesh => sys.part(MESH_CHIP).is_some(),
    }
}

/// Its place in `Strings::parts`.
const MESH_CHIP: usize = 2;

/// What was found, as a text for somebody who helps: the parts and how each of
/// them did, and nothing that tells one device from another.
#[must_use]
pub fn summary(sys: &dyn System, s: &Strings) -> Str<800> {
    let (was, mut out) = (sys.tested(), Str::new());
    out.push_str(&text!("HandOS {}\n{}\n", sys.version(), sys.info(Info::Model)) as &Str<96>);
    if let Some(day) = was.day {
        let d = DateTime::at(Moment { day, minute: 0 });
        out.push_str(&text!("{} {}-{:02}-{:02}\n", s.last_tested, d.year, d.month, d.day) as &Str<64>);
    }
    out.push_str("\n");
    for (t, v) in Test::ALL.iter().zip(was.found) {
        let word = if is_there(sys, *t) { s.verdicts[v as usize] } else { s.not_there };
        out.push_str(&text!("{}: {word}\n", s.tests[*t as usize]) as &Str<48>);
    }
    out.push_str("\n");
    for (i, name) in s.parts.iter().enumerate() {
        if let Some(p) = sys.part(i) {
            let word = if p.found { s.chip_answers } else { s.chip_silent };
            out.push_str(&text!("{name}: {} {word}\n", p.chip) as &Str<96>);
        }
    }
    out
}

/// What can be said of a part now.
fn finding(cx: &Cx<'_>, t: Test) -> Finding {
    let s = cx.s;
    let told = |works, seen| Finding { works, seen };
    let is_off = |r| cx.sys.radio(r).on != Some(true);
    match t {
        Test::Wifi if is_off(Radio::Wifi) => told(None, s.switched_off.into()),
        Test::Gps if is_off(Radio::Gps) => told(None, s.switched_off.into()),
        Test::Wifi => match cx.sys.networks() {
            n if n > 0 && cx.sys.networks_known() => told(Some(true), text!("{n} {}", s.networks_found)),
            _ => told(None, s.no_networks_yet.into()),
        },
        Test::Gps => match (0..).map_while(|i| cx.sys.satellite(i)).filter(|s| s.signal > 0).count() {
            0 => told(None, s.no_satellites.into()),
            n => told(Some(true), text!("{n} {}", s.satellites_heard)),
        },
        Test::Mesh => match cx.sys.part(MESH_CHIP) {
            Some(p) if p.found => told(Some(true), text!("{} {}", p.chip, s.chip_answers)),
            _ => told(Some(false), s.chip_silent.into()),
        },
        Test::Battery => {
            let b = cx.sys.battery();
            if !b.is_known() {
                return told(None, s.not_measured.into());
            }
            // What a lithium cell can have.
            let good = (3000..=4400).contains(&b.millivolts) && b.percent <= 100;
            told(Some(good), text!("{} %, {}.{:02} V", b.percent, b.millivolts / 1000, b.millivolts % 1000 / 10))
        }
        Test::Usb => told(None, if cx.sys.on_usb() { s.cable_in } else { s.cable_out }.into()),
        Test::Bluetooth if is_off(Radio::Bluetooth) => told(None, s.switched_off.into()),
        // One that is paired and far away was not heard.
        Test::Bluetooth => match (0..cx.sys.keyboards())
            .filter_map(|i| cx.sys.keyboard(i))
            .filter(|k| k.connected || !k.paired)
            .count()
        {
            0 => told(None, s.no_keyboard_yet.into()),
            n => told(Some(true), text!("{n} {}", s.keyboards_heard)),
        },
        Test::Card if !cx.sys.has(Part::Card) => told(None, s.no_card.into()),
        _ => cx.sys.finding(t).unwrap_or_default(),
    }
}

#[derive(Default)]
pub struct HardwareTest {
    list: ListState,
}

impl Screen for HardwareTest {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, was) = (cx.s, cx.sys.tested());
        ui.title_back(s.hardware_test);
        let line: Str<64> = match was.day {
            Some(d) => text!("{} {}", s.last_tested, s.day(d)),
            None if was.found == [Verdict::NotTried; Test::COUNT] => s.never_tested.into(),
            None => Str::new(),
        };
        ui.c.label(8, CONTENT.y + 5, 224, &line, &SMALL, Ink::Black);
        let area = Rect::new(0, CONTENT.y + 20, CONTENT.w, CONTENT.h - 20);
        let there = Test::ALL.map(|t| is_there(cx.sys, t));
        let event = ui.autofocus().list(area, ROW_COMPACT, Test::COUNT, &mut self.list, |c, r, i, on| {
            let (Some(name), Some(v)) = (s.tests.get(i), was.found.get(i)) else { return };
            let value = if there.get(i) == Some(&true) { s.verdicts[*v as usize] } else { s.not_there };
            draw_row(c, r, &Row::new(name).value(value), on);
        });
        if let Some(ListEvent::Open(i)) = event
            && there.get(i) == Some(&true)
        {
            return Nav::Go(Id::HardwareStep, i as u32);
        }
        let mut bar = ui.bar();
        let all = bar.left(s.test_all);
        if was.found != [Verdict::NotTried; Test::COUNT] && cx.sys.built(Feature::Request(Request::SaveTest)) {
            let save = Button::new(s.save_to_card);
            let save = if cx.sys.has(Part::Card) { save } else { save.disabled(s.free_of[1]) };
            // Whether it worked is said once it is written.
            if bar.right(save) {
                cx.sys.request(Request::SaveTest);
            }
        }
        if all {
            // What was found before is not true any more.
            cx.sys.set_tested(Tested::default());
            return Nav::Go(Id::HardwareStep, ALL);
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = restore_list(r);
    }
}

/// The keys as they lie on the device, each with its width in tenths of a
/// key; for those without a sign see [`name_of`]. The side key is not among
/// them: it locks the device.
#[rustfmt::skip]
static KEYS: [&[(Switch, &str, i32)]; 4] = [
    &[
        (Switch::Letter(b'q'), "Q", 10), (Switch::Letter(b'w'), "W", 10), (Switch::Letter(b'e'), "E", 10),
        (Switch::Letter(b'r'), "R", 10), (Switch::Letter(b't'), "T", 10), (Switch::Letter(b'y'), "Y", 10),
        (Switch::Letter(b'u'), "U", 10), (Switch::Letter(b'i'), "I", 10), (Switch::Letter(b'o'), "O", 10),
        (Switch::Letter(b'p'), "P", 10),
    ],
    &[
        (Switch::Letter(b'a'), "A", 10), (Switch::Letter(b's'), "S", 10), (Switch::Letter(b'd'), "D", 10),
        (Switch::Letter(b'f'), "F", 10), (Switch::Letter(b'g'), "G", 10), (Switch::Letter(b'h'), "H", 10),
        (Switch::Letter(b'j'), "J", 10), (Switch::Letter(b'k'), "K", 10), (Switch::Letter(b'l'), "L", 10),
        (Switch::Backspace, "⌫", 10),
    ],
    &[
        (Switch::Alt, "", 10), (Switch::Letter(b'z'), "Z", 10), (Switch::Letter(b'x'), "X", 10),
        (Switch::Letter(b'c'), "C", 10), (Switch::Letter(b'v'), "V", 10), (Switch::Letter(b'b'), "B", 10),
        (Switch::Letter(b'n'), "N", 10), (Switch::Letter(b'm'), "M", 10), (Switch::Dollar, "$", 10),
        (Switch::Enter, "⏎", 10),
    ],
    &[
        (Switch::Shift, "", 15), (Switch::Mic, "", 15), (Switch::Space, "", 40), (Switch::Sym, "", 15),
        (Switch::Shift, "", 15),
    ],
];

fn name_of(s: &'static Strings, k: Switch, sign: &'static str) -> &'static str {
    let [alt, shift, mic, sym] = s.key_names;
    match k {
        Switch::Alt => alt,
        Switch::Shift => shift,
        Switch::Mic => mic,
        Switch::Sym => sym,
        _ => sign,
    }
}

fn keys() -> impl Iterator<Item = (usize, Switch, &'static str, Rect)> {
    let row = |(j, row): (usize, &'static &'static [(Switch, &'static str, i32)])| {
        let mut x = 10;
        row.iter().map(move |(s, name, w)| {
            let r = Rect::new(x, 100 + j as i32 * 30, w * 22 / 10 - 2, 26);
            x += w * 22 / 10;
            (*s, *name, r)
        })
    };
    KEYS.iter().enumerate().flat_map(row).enumerate().map(|(i, (s, name, r))| (i, s, name, r))
}

/// Fields of the test for touch.
const FIELDS: (i32, i32) = (5, 5);
const FIELD: (i32, i32) = (48, 42);
const FIELDS_AT: i32 = 74;

fn field(n: i32) -> Rect {
    let (x, y) = (n % FIELDS.0, n / FIELDS.0);
    Rect::new(x * FIELD.0, FIELDS_AT + y * FIELD.1, FIELD.0, FIELD.1)
}

/// The pictures for the display, for the eye: even black, white and grey, and
/// a frame at the very edge.
const PICTURES: u8 = 4;

fn picture(c: &mut Canvas<'_>, n: u8) {
    c.fill(SCREEN, if n == 0 { Ink::Black } else { Ink::White });
    match n {
        2 => c.pattern(SCREEN, Fill::P50),
        3 => (0..8).for_each(|i| c.frame(SCREEN.inset(i * 14), 1, Ink::Black)),
        _ => {}
    }
}

#[derive(Default)]
pub struct HardwareStep {
    test: usize,
    all: bool,
    /// The keys or fields that were there, one bit each.
    seen: u64,
    /// For the display the picture, from 1; for sound and the motor 1 after it was
    /// heard or felt; for
    /// the motion sensor how often it was asked.
    stage: u8,
    found: Option<bool>,
    /// Where down was for the motion sensor when its test began.
    down: Option<[i32; 3]>,
    /// Whether a cable was in when its test began.
    cable: bool,
    /// The key that ended the test is still to be heard as a typed one.
    last_key: bool,
}

impl HardwareStep {
    fn part(&self) -> Test {
        Test::ALL.get(self.test).copied().unwrap_or(Test::Battery)
    }

    /// Only the owner can tell.
    fn asks(&self) -> bool {
        matches!((self.part(), self.stage), (Test::Lights, _) | (Test::Sound | Test::Vibration | Test::Display, 1..))
    }

    fn begin(&mut self, cx: &mut Cx<'_>, test: usize) {
        *self = Self { test, all: self.all, cable: cx.sys.on_usb(), ..Self::default() };
        // Numbers that stand still on the page Sensors would never change here.
        if self.part() == Test::Motion {
            cx.sys.hold_sensors(false);
        }
        if self.part() == Test::Bluetooth && cx.sys.radio(Radio::Bluetooth).on == Some(true) {
            cx.sys.look_for_keyboards();
        }
        cx.sys.run_test(Some(self.part()));
    }

    /// The motion sensor has felt that the device was turned. Its first
    /// numbers may be from an earlier look.
    fn turned(&mut self, cx: &Cx<'_>) -> bool {
        let now = cx.sys.reading(Sense::Motion);
        if self.stage < OLD_LOOKS {
            self.stage += 1;
            return false;
        }
        let [Some(x), Some(y), Some(z)] = now else { return false };
        let down = self.down.get_or_insert([x, y, z]);
        down.iter().zip([x, y, z]).any(|(a, b)| a.abs_diff(b) >= TURNED)
    }

    fn answer(&mut self, cx: &Cx<'_>) -> Option<bool> {
        match self.part() {
            Test::Motion => self.turned(cx).then_some(true),
            Test::Usb => (cx.sys.on_usb() != self.cable).then_some(true),
            t => finding(cx, t).works,
        }
    }

    fn judge(&mut self, cx: &mut Cx<'_>, good: bool) {
        self.found = Some(good);
        let mut all = cx.sys.tested();
        if let Some(v) = all.found.get_mut(self.test) {
            *v = if good { Verdict::Passed } else { Verdict::Failed };
        }
        all.day = cx.today();
        cx.sys.set_tested(all);
    }

    /// The next part that can be tested, or back to the list.
    fn next(&mut self, cx: &mut Cx<'_>) -> Nav {
        let next = (self.test + 1..Test::COUNT).find(|i| self.all && is_there(cx.sys, Test::ALL[*i]));
        match next {
            Some(i) => {
                self.begin(cx, i);
                Nav::Stay
            }
            None => Nav::Back,
        }
    }

    fn keys(&self, c: &mut Canvas<'_>, s: &'static Strings) {
        for (i, key, sign, r) in keys() {
            let name = name_of(s, key, sign);
            let on = self.seen >> i & 1 != 0;
            c.round_frame(r, 3, 1, Ink::Black);
            if on {
                c.round(r, 3, Ink::Black);
            }
            let (font, y) = if name.len() > 1 && name.is_ascii() { (&SMALL, 9) } else { (&UI_BOLD, 8) };
            c.label_centre(r.x + r.w / 2, r.y + y, r.w - 3, name, font, if on { Ink::White } else { Ink::Black });
        }
    }

    fn fields(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let area = Rect::new(0, FIELDS_AT, SCREEN.w, FIELDS.1 * FIELD.1);
        if self.found.is_none()
            && let Some(g) = ui.gesture(area)
        {
            ui.take();
            let at: Option<Point> = match g {
                Gesture::Down(p) | Gesture::Tap(p) | Gesture::Hold(p) => Some(p),
                Gesture::Drag { at, .. } | Gesture::Drop { at, .. } => Some(at),
                _ => None,
            };
            let hit = at.and_then(|p| (0..FIELDS.0 * FIELDS.1).find(|n| field(*n).contains(p)));
            self.seen |= hit.map_or(0, |n| 1 << n);
            if self.seen == (1 << (FIELDS.0 * FIELDS.1)) - 1 {
                self.judge(cx, true);
            }
        }
        for n in 0..FIELDS.0 * FIELDS.1 {
            let r = field(n).inset(2);
            if self.seen >> n & 1 != 0 { ui.c.fill(r, Ink::Black) } else { ui.c.frame(r, 1, Ink::Black) }
        }
    }

    fn buttons(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, t) = (cx.s, self.part());
        let mut bar = ui.bar();
        if self.found.is_some() {
            let go = bar.left(Button::new(if self.all { s.next } else { s.done }).enter());
            return if go { self.next(cx) } else { Nav::Stay };
        }
        let mut found = None;
        if matches!(t, Test::Sound | Test::Vibration) {
            let play = if self.stage == 0 { Button::new(s.play).enter() } else { Button::new(s.play) };
            if bar.left(play) {
                cx.sys.request(if t == Test::Sound { Request::TrySound } else { Request::TryShake });
                self.stage = 1;
                return Nav::Stay;
            }
        }
        if t == Test::Display && self.stage == 0 {
            if bar.left(Button::new(s.start).enter()) {
                self.stage = 1;
            }
        } else if self.asks() {
            for (name, good) in [(s.yes, true), (s.no, false)] {
                if bar.left(name) {
                    found = Some(good);
                }
            }
        } else if !matches!(t, Test::Sound | Test::Vibration) && bar.left(s.test_fails) {
            found = Some(false);
        }
        let skip = bar.right(s.skip);
        if let Some(good) = found {
            // The owner has just said it: no need to show it again.
            self.judge(cx, good);
            return self.next(cx);
        }
        if skip { self.next(cx) } else { Nav::Stay }
    }
}

impl Screen for HardwareStep {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.all = arg & ALL != 0;
        self.begin(cx, (arg % ALL) as usize);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, t) = (cx.s, self.part());
        if t == Test::Display && (1..=PICTURES).contains(&self.stage) {
            picture(&mut ui.c, self.stage - 1);
            let next = ui.press().is_some_and(|p| !p.repeat) || matches!(ui.gesture(SCREEN), Some(Gesture::Tap(_)));
            if ui.input().is_some() {
                ui.take();
            }
            self.stage += u8::from(next);
            return Nav::Stay;
        }
        ui.title_back(s.tests[self.test.min(Test::COUNT - 1)]);
        // Every key belongs to the test, those of the buttons too.
        if t == Test::Keys && ui.press().is_some() && (self.found.is_none() || core::mem::take(&mut self.last_key)) {
            ui.take();
        }
        let y = ui.c.prose((8, CONTENT.y + 8), 224, 16, s.test_texts[t as usize], &UI, Ink::Black, 150) + 8;
        let mut seen = Finding::default();
        match t {
            Test::Keys => self.keys(&mut ui.c, s),
            Test::Touch => self.fields(ui, cx),
            Test::Display if self.stage > 0 => seen.seen = s.test_seen.into(),
            Test::Sound if self.stage > 0 => seen.seen = s.test_heard.into(),
            Test::Vibration if self.stage > 0 => seen.seen = s.test_felt.into(),
            Test::Display | Test::Sound | Test::Vibration => {}
            _ => {
                seen = finding(cx, t);
                if self.found.is_none() {
                    // At fixed times: a page that is drawn often would put it off for ever.
                    ui.wake_at((ui.now / LOOK_MS + 1) * LOOK_MS);
                }
            }
        }
        ui.c.prose((8, y), 224, 16, &seen.seen, &UI_BOLD, Ink::Black, BAR_TOP - 3);
        let found = self.found;
        let to = self.buttons(ui, cx);
        if let Some(good) = found {
            let word = s.verdicts[if good { Verdict::Passed } else { Verdict::Failed } as usize];
            ui.c.label_right(232, BAR_TOP + 13, 90, word, &UI_BOLD, Ink::Black);
        }
        to
    }

    /// What a part says of itself is taken here: drawing changes nothing.
    fn beat(&mut self, cx: &mut Cx<'_>, _: bool) {
        // Of these the owner says it, or the page sees it.
        let own = matches!(
            self.part(),
            Test::Keys | Test::Touch | Test::Display | Test::Sound | Test::Lights | Test::Vibration
        );
        if self.found.is_none()
            && !own
            && let Some(good) = self.answer(cx)
        {
            self.judge(cx, good);
        }
    }

    fn switch(&mut self, cx: &mut Cx<'_>, key: Switch, down: bool) {
        if self.part() != Test::Keys || !down {
            return;
        }
        if self.found.is_some() {
            self.last_key = false;
            return;
        }
        let hit = keys().filter(|k| k.1 == key).fold(0, |all, k| all | 1 << k.0);
        self.seen |= hit;
        if self.seen == (1 << keys().count()) - 1 {
            self.last_key = true;
            self.judge(cx, true);
        }
    }

    fn save(&self) -> Resume {
        Resume([self.test as u32, 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, cx: &mut Cx<'_>, r: &Resume) {
        self.begin(cx, r.0[0] as usize);
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        cx.sys.run_test(None);
    }
}
