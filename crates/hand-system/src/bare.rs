//! What a device has that no part of this crate does: the settings, the
//! calculator's tape, and whatever the firmware has found out about the
//! hardware. Everything else that the screens ask for is missing here, and
//! they say so.
//!
//! [`Fake`](hand_apps::fake::Fake) is for pictures: it has invented data.
//! [`Bare`] is for the device, and has nowhere to keep any.

use crate::doze::{Reasons, Why};
use crate::drift::Drift;
use crate::motion::Motion;
use crate::saver::Saver;
use hand_apps::Id;
use hand_apps::services::*;
use hand_apps::strings::Strings;
use hand_apps::zones;
use hand_pim::time::Local;
use hand_pim::zone::ZoneRule;
use hand_ui::{Str, text};

/// What [`Joined`](crate::Joined) takes from its `rest`.
pub trait Rest: Device + Power + Radios + Phone + Settings + Clocks + Sensors + Bench + Tape {}
impl<T: Device + Power + Radios + Phone + Settings + Clocks + Sensors + Bench + Tape> Rest for T {}

/// Parts in `Strings::parts`.
const PARTS: usize = 7;
const LINES: usize = 8;

/// Who has set the clock. The numbers are places in `Strings::from_clock`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Source {
    #[default]
    Hand,
    Network,
    Gps,
}

/// How the clock came to its time, or why it has none.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ClockNews {
    pub by: Source,
    /// Minutes since then.
    pub ago: u32,
    /// The satellite receiver is on for the time.
    pub looking: bool,
    /// Minutes since it last found none.
    pub tried: Option<u32>,
}

/// See the [module's](self) description. The firmware writes into the public
/// fields what it knows. Whatever it leaves alone counts as missing.
pub struct Bare {
    /// UTC. What the screens show is the owner's time: [`Device::now`].
    pub now: DateTime,
    pub knows_time: bool,
    pub clock: ClockNews,
    /// In UTC, for [`Settings::other_time`]; and what the owner said about it.
    /// Take that.
    pub other_time: Option<DateTime>,
    pub time_choice: Option<bool>,
    /// Start-up progress in percent.
    pub started: u8,
    pub battery: Battery,
    /// Something is in the USB port, also if the battery is not charging.
    pub plugged: bool,
    /// For these: it is there, and something works it.
    pub modem: bool,
    pub audio: bool,
    /// Something plays files too, not only the sounds of the device.
    pub music: bool,
    /// There is a light, at least that of the keys.
    pub lights: bool,
    /// The screen has one too. No part tells, so the board's port has to know.
    pub screen_light: bool,
    /// What the motion sensor tells.
    pub motion: Motion,
    /// Whether each is on, in the order of [`Radio`]. `None`: nothing works
    /// it, and its switch does nothing.
    pub radios: [Option<bool>; Radio::ALL.len()],
    /// The radio of the mesh may send. One that only listens shows who is near, and nobody can write with it.
    pub mesh_sends: bool,
    /// It is switched on, and its chip does not work.
    pub mesh_fails: bool,
    /// What keeps the processor awake; `None`: nobody can tell.
    pub drift: Drift,
    pub awake: Option<Reasons>,
    /// The name of the model, as far as it is known.
    pub model: &'static str,
    /// The number of the release; 0 if it is none.
    pub build: u32,
    /// The chips that were looked for at the start; `None` was not looked
    /// for, and is not listed.
    pub parts: [Option<PartRow>; PARTS],
    pub usb: UsbUse,
    /// The port can give the card to a computer.
    pub card_reader: bool,
    /// The last thing the system was asked to do. Take it.
    pub action: Option<Action>,
    /// The last request of a settings page. Take it.
    pub request: Option<Request>,
    pub crash: Option<Crash>,
    /// The part under test. Whoever works it does what [`Bench::run_test`]
    /// says as long as this stands.
    pub testing: Option<Test>,
    /// Apps that cannot work here at all, though this program has them: on the
    /// page Try the recorder, as it has no microphone.
    pub lacks: &'static [Id],
    /// There is a motor.
    pub can_shake: bool,
    /// All lights go on while they are tested.
    pub can_light: bool,
    /// Satellites and positions of the receiver reach [`Map`](crate::map::Map).
    pub can_locate: bool,
    /// What it says while it is tested; `None`: nothing works it.
    pub microphone: Option<Finding>,
    tested: Tested,
    version: &'static str,
    words: &'static Strings,
    pub(crate) flags: [bool; 4],
    pub(crate) saver: Saver,
    light: i32,
    volume: i32,
    prefs: [i32; Pref::COUNT],
    mesh_name: Str<32>,
    wakes: Wakes,
    cities: Cities,
    calc: CalcState,
    calc_lines: [Str<64>; 3],
    /// The last line first.
    tape: [Option<(Str<64>, f64)>; LINES],
    /// For Undo.
    cleared: [Option<(Str<64>, f64)>; LINES],
}

impl Bare {
    /// A device that knows nothing yet. `version` is the firmware's.
    #[must_use]
    pub fn new(words: &'static Strings, version: &'static str) -> Self {
        Self {
            now: DateTime::at(Moment::default()),
            knows_time: false,
            clock: ClockNews::default(),
            other_time: None,
            time_choice: None,
            started: 0,
            battery: Battery::default(),
            plugged: false,
            modem: false,
            audio: false,
            music: false,
            lights: false,
            screen_light: false,
            motion: Motion::default(),
            radios: [None; Radio::ALL.len()],
            mesh_sends: false,
            mesh_fails: false,
            drift: Drift::default(),
            awake: None,
            model: "T-Deck Pro",
            build: 0,
            parts: [None; PARTS],
            usb: UsbUse::default(),
            card_reader: false,
            action: None,
            request: None,
            crash: None,
            version,
            words,
            flags: [false; 4],
            saver: Saver::default(),
            light: 35,
            volume: 60,
            prefs: Pref::FIRST,
            mesh_name: Str::new(),
            wakes: Wakes::default(),
            cities: Cities::default(),
            testing: None,
            lacks: &[],
            can_shake: false,
            can_light: false,
            can_locate: false,
            microphone: None,
            tested: Tested::default(),
            calc: CalcState::START,
            calc_lines: [Str::new(); 3],
            tape: [None; LINES],
            cleared: [None; LINES],
        }
    }

    /// Whether the owner wants this radio on and nothing speaks against it.
    #[must_use]
    pub fn is_on(&self, r: Radio) -> bool {
        // A receiver may stay on in an aeroplane.
        self.radios[r as usize] == Some(true)
            && !self.saver.hushed[r as usize]
            && (r == Radio::Gps || !self.flag(Flag::Aeroplane))
    }

    /// Whether there is a radio that can send to the mesh.
    fn can_mesh(&self) -> bool {
        self.mesh_sends && self.radios[Radio::Mesh as usize].is_some()
    }

    /// The rule of the owner's time zone.
    fn zone(&self) -> ZoneRule {
        zones::zone(self.pref(Pref::Zone)).rule(&ZoneRule::UTC)
    }

    fn clock_says(&self) -> Str<48> {
        let (w, c) = (self.words, self.clock);
        let ago = |m: u32| -> Str<16> {
            match m {
                0..60 => text!("{m} min {}", w.ago),
                60..2880 => text!("{} h {}", m / 60, w.ago),
                _ => text!("{} d {}", m / 1440, w.ago),
            }
        };
        match c.tried {
            _ if c.looking => w.gps_looks.into(),
            _ if self.knows_time => text!("{}, {}", w.from_clock[c.by as usize], ago(c.ago)),
            Some(m) => text!("{}, {}", w.gps_vain, ago(m)),
            None => w.no_time_why.into(),
        }
    }

    /// A time in UTC as the owner's.
    fn here(&self, utc: DateTime) -> DateTime {
        let m = utc.moment();
        let l = self.zone().to_local(i64::from(m.day) * 86_400 + i64::from(m.minute) * 60);
        DateTime::at(Moment { day: l.day, minute: (l.secs / 60) as u16 })
    }

    /// The choice of a row in a table of settings.
    fn chosen(&self, row: &hand_apps::strings::Item, p: Pref) -> Str<32> {
        usize::try_from(self.pref(p)).ok().and_then(|i| row.options.get(i)).map_or(Str::new(), |o| (*o).into())
    }
}

impl Device for Bare {
    fn now(&self) -> DateTime {
        self.here(self.now)
    }
    fn knows_time(&self) -> bool {
        self.knows_time
    }
    fn version(&self) -> &str {
        self.version
    }
    fn build(&self) -> u32 {
        self.build
    }
    /// [`Joined`](crate::joined::Joined) counts them.
    fn minutes_up(&self) -> u32 {
        0
    }
    fn started(&self) -> u8 {
        self.started
    }
    fn drift(&self) -> Option<[u8; 4]> {
        self.drift.write()
    }
    fn set_drift(&mut self, kept: [u8; 4]) {
        self.drift.read(kept);
    }
    /// The card is [`Folder`](crate::folder::Folder)'s.
    fn has(&self, p: Part) -> bool {
        match p {
            Part::Modem => self.modem,
            // Without a card too: the app says then that there is none.
            Part::Music => self.audio && self.music,
            Part::Audio => self.audio,
            Part::ScreenLight => self.screen_light,
            Part::Motion => !self.motion.lacks,
            Part::KeyLight => self.lights,
            Part::Card => false,
        }
    }
    /// What the firmware does not do yet. Whoever builds something takes it
    /// out here, and its row or button is there.
    fn built(&self, f: Feature) -> bool {
        match f {
            // Only a model with sound can make one.
            Feature::Request(Request::TrySound)
            | Feature::Pref(
                Pref::MessageSound | Pref::AlarmSound | Pref::Speech | Pref::SpeechVolume | Pref::SpeechRate,
            ) => self.audio,
            Feature::Pref(Pref::LightTime | Pref::KeyLight) => self.lights,
            Feature::Pref(Pref::RaiseToWake) => self.lights && self.motion.works,
            Feature::Pref(Pref::OnlineMap) => self.radios[Radio::Wifi as usize].is_some(),
            Feature::Pref(Pref::Region) => self.can_mesh(),
            Feature::Pref(Pref::KeyLayout) => self.radios[Radio::Bluetooth as usize].is_some(),
            // Those are the matter of `care`.
            Feature::Request(Request::TryShake) => self.can_shake,
            Feature::Request(
                Request::SaveTest | Request::SaveCrash | Request::EjectCard | Request::UseCard | Request::FormatCard,
            ) => true,
            // The page says itself if this build has no key.
            Feature::Request(Request::LookForUpdate | Request::InstallUpdate(_)) => true,
            // Only with a key, and with a place on the network: see `Updates::looks_online`.
            Feature::Usb(UsbUse::CardReader) => self.card_reader,
            Feature::Planned | Feature::Request(_) | Feature::Usb(_) => false,
            Feature::Act(a) => {
                matches!(a, Action::Clean | Action::Restart | Action::Install | Action::SwitchOff)
            }
            Feature::Pref(p) => !matches!(p, Pref::LookForUpdates | Pref::EarlyVersions),
            // Until something sends, by mesh, over the Wi-Fi or as text messages.
            Feature::App(id) if self.lacks.contains(&id) => false,
            Feature::App(Id::Messages) => self.modem || self.can_mesh() || self.radios[Radio::Wifi as usize].is_some(),
            Feature::App(Id::Post | Id::WriteTo | Id::SendPicture) => self.radios[Radio::Wifi as usize].is_some(),
            // To hear who is near is enough for these.
            Feature::App(Id::MeshRadio | Id::MeshNode | Id::MeshLink | Id::ChannelAdd) => self.can_mesh(),
            Feature::App(Id::Channel) => self.radios[Radio::Mesh as usize].is_some(),
            Feature::App(Id::Nodes) => {
                self.radios[Radio::Mesh as usize].is_some() || self.radios[Radio::Wifi as usize].is_some()
            }
            Feature::App(Id::Vpn | Id::VpnEdit | Id::VpnFiles | Id::VpnOpened) => {
                self.radios[Radio::Wifi as usize].is_some()
            }
            // Without Wi-Fi the only host is the device itself.
            Feature::App(Id::HostEdit | Id::HostFiles) => self.radios[Radio::Wifi as usize].is_some(),
            Feature::App(_) => true,
            Feature::Flag(_) => true,
        }
    }
    fn flag(&self, f: Flag) -> bool {
        self.flags[f as usize]
    }
    fn is_chosen(&self, f: Flag) -> bool {
        f != Flag::Saver || !self.saver.by_itself
    }
    fn set_flag(&mut self, f: Flag, on: bool) {
        match f {
            Flag::Saver => self.switch_saver(on),
            _ => self.flags[f as usize] = on,
        }
    }
    fn level(&self, l: Level) -> i32 {
        match l {
            Level::ScreenLight => self.light,
            Level::Volume => self.volume,
        }
    }
    fn set_level(&mut self, l: Level, v: i32) {
        match l {
            Level::ScreenLight => self.light = v,
            Level::Volume => self.volume = v,
        }
    }
    /// Empty where nothing is known; the security and storage pages are the
    /// matter of [`Joined`](crate::Joined).
    fn setting(&self, page: usize) -> Str<32> {
        let w = self.words;
        match page {
            0 => {
                let mut out: Str<32> = Str::new();
                let names = [w.wifi, w.bluetooth, w.mesh, w.cellular, w.gps];
                for (_, name) in Radio::ALL.iter().zip(names).filter(|r| self.is_on(*r.0)) {
                    out.push_str(if out.is_empty() { "" } else { ", " });
                    out.push_str(name);
                }
                if out.is_empty() { w.off.into() } else { out }
            }
            1 if self.flag(Flag::Night) => w.night.into(),
            2 if self.flag(Flag::Silent) => w.silent_on.into(),
            2 if self.audio => text!("{} {} %", w.volume, self.volume),
            4 if self.battery.is_known() && self.on_usb() => text!("{} %, {}", self.battery.percent, w.on_usb),
            4 if self.battery.is_known() => text!("{} %", self.battery.percent),
            7 if !self.knows_time => w.not_set.into(),
            7 => self.chosen(&w.time[0], Pref::TimeFrom),
            8 => w.language[0].options.first().map_or(Str::new(), |o| (*o).into()),
            14 if self.pref(Pref::NightBackup) != 0 => w.backup_night.name.into(),
            11 => text!("{} {}", w.home, self.version),
            _ => Str::new(),
        }
    }
    fn act(&mut self, a: Action) {
        self.action = Some(a);
    }
    fn set_usb(&mut self, u: UsbUse) {
        self.usb = u;
    }
    fn on_usb(&self) -> bool {
        self.plugged || self.battery.charging
    }
}

impl Power for Bare {
    fn battery(&self) -> Battery {
        self.battery
    }
    /// That is the matter of [`drain`](crate::drain).
    fn holding(&self, l: Load) -> Option<Holding> {
        let mut h = Holding::default();
        match l {
            Load::Processor => {
                let awake = self.awake?;
                for (_, name) in Why::ALL.iter().zip(self.words.awake_for).filter(|(w, _)| awake.has(**w)) {
                    h.add(name);
                }
                h.on = !awake.is_empty();
            }
            Load::Sound if !self.audio => return None,
            Load::Sound | Load::Card => {}
            l => {
                let r = l.radio()?;
                h.on = self.radio(r).on?;
                // Switched off, it still helps the clock.
                if l == Load::Gps && self.clock.looking {
                    (h.on, h.by) = (true, self.words.gps_for_time.into());
                }
            }
        }
        Some(h)
    }
    fn hour(&self, _: usize) -> Option<Hour> {
        None
    }
}

impl Radios for Bare {
    fn radio(&self, r: Radio) -> RadioState {
        let on = self.radios[r as usize].map(|_| self.is_on(r));
        let word = match on {
            Some(true) => self.words.on,
            Some(false) => self.words.off,
            None => self.words.not_there,
        };
        // Switched off, it still helps the clock.
        let for_time = r == Radio::Gps && on == Some(false) && self.clock.looking;
        // Who keeps it off although the owner wants it.
        let wanted = self.radios[r as usize] == Some(true);
        let plane = wanted && r != Radio::Gps && self.flag(Flag::Aeroplane);
        let saved = wanted && self.saver.hushed[r as usize];
        let detail = match () {
            () if for_time => self.words.gps_for_time,
            () if plane => self.words.off_in_plane,
            () if saved => self.words.off_to_save,
            _ if r == Radio::Mesh && on == Some(true) && self.mesh_fails => self.words.chip_silent,
            _ if r == Radio::Mesh && on == Some(true) && !self.mesh_sends => self.words.only_listens,
            #[cfg(feature = "mesh-sends")]
            _ if r == Radio::Mesh && on == Some(true) => match crate::air::Plan::chosen(self).and_then(|p| p.air()) {
                Some(a) => {
                    return RadioState {
                        on,
                        short: word.into(),
                        detail: text!("{}.{:03} MHz", a.khz / 1000, a.khz % 1000),
                    };
                }
                None if self.pref(Pref::MeshPreset) == 0 => self.words.no_region_short,
                None => self.words.only_listens,
            },
            _ => word,
        };
        let short = match () {
            () if plane => self.words.plane_short,
            () if saved => self.words.saver_short,
            () => word,
        };
        RadioState { on, short: short.into(), detail: detail.into() }
    }
    fn set_radio(&mut self, r: Radio, on: bool) {
        if let Some(r) = &mut self.radios[r as usize] {
            *r = on;
        }
        // The owner's word about one radio counts more than the saver.
        self.saver.hushed[r as usize] = false;
    }
    fn networks(&self) -> usize {
        0
    }
    fn network(&self, _: usize) -> Option<Network> {
        None
    }
    fn join(&mut self, _: usize, _: &str) {}
}

/// There is no telephone yet.
impl Phone for Bare {
    fn call(&self) -> Option<Call> {
        None
    }
    fn dial(&mut self, _: &str) {}
    fn hang_up(&mut self) {}
    fn set_call(&mut self, _: bool, _: bool) {}
    fn tone(&mut self, _: char) {}
    fn past_calls(&self) -> usize {
        0
    }
    fn past_call(&self, _: usize) -> Option<PastCall> {
        None
    }
    fn whose(&self, _: &str) -> Str<48> {
        Str::new()
    }
}

impl Settings for Bare {
    fn pref(&self, p: Pref) -> i32 {
        self.prefs[p as usize]
    }
    fn set_pref(&mut self, p: Pref, v: i32) {
        self.prefs[p as usize] = v;
    }
    fn info(&self, i: Info) -> Str<48> {
        match i {
            Info::ClockSet => self.clock_says(),
            Info::ClockFrom => self.words.from_clock[self.clock.by as usize].into(),
            Info::Model => self.model.into(),
            Info::Lock => Str::new(),
        }
    }
    fn set_clock(&mut self, t: DateTime) {
        let m = t.moment();
        let utc = self.zone().to_utc(Local { day: m.day, secs: u32::from(m.minute) * 60 }).div_euclid(60);
        let utc = Moment { day: utc.div_euclid(1440) as Day, minute: utc.rem_euclid(1440) as u16 };
        (self.now, self.knows_time) = (DateTime::at(utc), true);
    }
    fn other_time(&self) -> Option<DateTime> {
        self.other_time.map(|t| self.here(t))
    }
    fn choose_time(&mut self, other: bool) {
        (self.other_time, self.time_choice) = (None, Some(other));
    }
    fn mesh_name(&self) -> Str<32> {
        self.mesh_name
    }
    fn set_mesh_name(&mut self, name: &str) {
        self.mesh_name = name.into();
    }
    fn card_space(&self) -> Option<Space> {
        None
    }
    fn inner_space(&self) -> Space {
        Space::default()
    }
    fn used(&self, _: usize) -> Option<u32> {
        None
    }
    fn part(&self, i: usize) -> Option<PartRow> {
        self.parts.get(i).copied().flatten()
    }
    fn request(&mut self, r: Request) {
        self.request = Some(r);
    }
    fn crash(&self) -> Option<Crash> {
        self.crash
    }
}

/// Timer and stopwatch are [`Joined`](crate::Joined)'s own.
impl Clocks for Bare {
    fn city(&self, i: usize) -> Option<City> {
        let m = self.now.moment();
        self.cities.get(i, self.pref(Pref::Zone), i64::from(m.day) * 86_400 + i64::from(m.minute) * 60)
    }
    fn add_city(&mut self, zone: i32) -> bool {
        self.cities.add(zone)
    }
    fn swap_cities(&mut self, a: usize, b: usize) {
        self.cities.swap(a, b);
    }
    fn trash_city(&mut self, i: usize) {
        self.cities.trash(i);
    }
    fn restore_city(&mut self) {
        self.cities.restore();
    }
    fn wake(&self, i: usize) -> Option<Wake> {
        self.wakes.get(i)
    }
    fn set_wake(&mut self, i: usize, w: &Wake) {
        self.wakes.set(i, w);
    }
    fn add_wake(&mut self, w: &Wake) -> Option<u32> {
        self.wakes.add(w)
    }
    fn trash_wake(&mut self, i: usize) {
        self.wakes.trash(i);
    }
    fn restore_wake(&mut self) {
        self.wakes.restore();
    }
    fn rings_at(&self, i: usize) -> Option<Moment> {
        let w = self.wake(i).filter(|w| w.on && self.knows_time)?;
        Some(w.next(self.now().moment()))
    }
    fn timer(&self) -> Timer {
        Timer::default()
    }
    fn start_timer(&mut self, _: u32) {}
    fn pause_timer(&mut self, _: bool) {}
    fn stopwatch(&self) -> Stopwatch {
        Stopwatch::default()
    }
    fn lap(&self, _: usize) -> (u32, u32) {
        (0, 0)
    }
    fn run_stopwatch(&mut self, _: bool) {}
    fn add_lap(&mut self) {}
    fn reset_stopwatch(&mut self) {}
}

/// Card and networks are the matter of [`Joined`](crate::Joined).
impl Bench for Bare {
    fn finding(&self, t: Test) -> Option<Finding> {
        match t {
            Test::Vibration => self.can_shake.then(Finding::default),
            Test::Lights => self.can_light.then(Finding::default),
            Test::Gps => self.can_locate.then(Finding::default),
            Test::Microphone => self.microphone,
            Test::Motion => self.motion.works.then(Finding::default),
            _ => None,
        }
    }
    fn run_test(&mut self, t: Option<Test>) {
        self.testing = t;
        // What was seen in an earlier test proves nothing now.
        if let Some(f) = &mut self.microphone {
            *f = Finding::default();
        }
    }
    fn tested(&self) -> Tested {
        self.tested
    }
    fn set_tested(&mut self, t: Tested) {
        self.tested = t;
    }
}

impl Sensors for Bare {
    fn reading(&self, s: Sense) -> [Option<i32>; 3] {
        self.motion.reading(s)
    }
    fn chart(&self, s: Sense, k: usize, out: &mut [i8; CHART]) -> bool {
        self.motion.chart(s, k, out)
    }
    fn hold_sensors(&mut self, on: bool) {
        self.motion.held = on;
    }
    fn sensors_held(&self) -> bool {
        self.motion.held
    }
}

impl Tape for Bare {
    fn calc(&self) -> CalcState {
        self.calc
    }
    fn set_calc(&mut self, c: CalcState) {
        self.calc = c;
    }
    fn calc_line(&self, page: u8) -> Str<64> {
        self.calc_lines.get(usize::from(page)).copied().unwrap_or_default()
    }
    fn set_calc_line(&mut self, page: u8, line: &str) {
        if let Some(l) = self.calc_lines.get_mut(usize::from(page)) {
            *l = line.into();
        }
    }
    fn tape(&self, back: usize) -> Option<(Str<64>, f64)> {
        self.tape.get(back).copied().flatten()
    }
    fn add_tape(&mut self, what: &str, result: f64) {
        self.tape.rotate_right(1);
        self.tape[0] = Some((what.into(), result));
    }
    fn clear_tape(&mut self) {
        self.cleared = core::mem::take(&mut self.tape);
    }
    fn restore_tape(&mut self) {
        let free = self.tape.iter_mut().filter(|l| l.is_none());
        free.zip(core::mem::take(&mut self.cleared)).for_each(|(to, l)| *to = l);
    }
}
