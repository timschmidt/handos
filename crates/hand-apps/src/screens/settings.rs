//! `09-settings`: one flat list; each row shows its present value. Its
//! pages, `84` to `93`, are tables of rows and three pages of their own.

use super::Id;
use super::parts::{choose, light_name, restore_list, save_list, set_level};
use super::pin::what;
use crate::screen::{Cx, Message, Nav, Question, Reply, Resume, Screen};
use crate::services::{
    Action, CardUse, DateTime, Day, ERASE_AFTER, Feature, Flag, Info, Level, Moment, Part, Pref, Request, Space,
    is_missed, movement,
};
use crate::strings::{Item, Strings, size};
use crate::zones;
use hand_pim::zone::Zone;
use hand_ui::font::{HEAD, SMALL, UI, UI_BOLD};
use hand_ui::tokens::layout::{ROW, ROW_COMPACT};
use hand_ui::{
    BAR_TOP, Button, CONTENT, Image, Ink, ListEvent, ListState, Movement, Rect, Row, SCREEN, Str, Ui, draw_progress,
    draw_row, icons, text,
};

/// The icons, in the order of `Strings::pages`.
static ICONS: [&Image; 14] = [
    &icons::LAYERS,
    &icons::EDIT,
    &icons::PLAY,
    &icons::KEYBOARD,
    &icons::ALERT,
    &icons::LOCK,
    &icons::FOLDER,
    &icons::REPEAT,
    &icons::SHARE,
    &icons::PERSON,
    &icons::DOWNLOAD,
    &icons::FILE,
    &icons::SHARE,
    &icons::SHIELD,
];

// Arguments of `Id::SettingsPage`: places in `Strings::pages`.
const RADIOS: u32 = 0;
const DISPLAY: u32 = 1;
const SOUND: u32 = 2;
const KEYS: u32 = 3;
const POWER: u32 = 4;
pub const SECURITY: u32 = 5;
const STORAGE: u32 = 6;
pub(crate) const TIME: u32 = 7;
pub const LANGUAGE: u32 = 8;
const ACCESS: u32 = 9;
const UPDATES: u32 = 10;
const ABOUT: u32 = 11;
const COMPUTERS: u32 = 12;
const VPN: u32 = 13;

/// The pages in the order of their rows, first those that are there. About
/// comes last.
fn pages(cx: &Cx<'_>) -> [Option<usize>; ICONS.len()] {
    let is_there = |page: &u32| match *page {
        COMPUTERS => cx.sys.has_sync(),
        VPN => cx.sys.built(Feature::App(Id::Vpn)),
        UPDATES => cx.sys.built(Feature::Request(Request::LookForUpdate)),
        _ => true,
    };
    let mut out = [None; ICONS.len()];
    let all = [RADIOS, VPN].into_iter().chain(DISPLAY..=UPDATES).chain([COMPUTERS, ABOUT]).filter(is_there);
    out.iter_mut().zip(all).for_each(|(o, page)| *o = Some(page as usize));
    out
}

#[derive(Default)]
pub struct Settings {
    list: ListState,
}

impl Screen for Settings {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.settings);
        let pages = pages(cx);
        let count = pages.iter().flatten().count();
        let opened = ui.autofocus().list(CONTENT, ROW, count, &mut self.list, |c, r, i, sel| {
            let Some(Some(i)) = pages.get(i).copied() else { return };
            let value = cx.sys.setting(i);
            let name = s.pages.get(i).copied().unwrap_or("");
            draw_row(c, r, &Row::new(name).second(&value).icon(ICONS[i]).chevron(), sel);
        });
        let mut nav = Nav::Stay;
        if let Some(ListEvent::Open(i)) = opened
            && let Some(Some(page)) = pages.get(i).copied()
        {
            nav = match page as u32 {
                RADIOS => Nav::Go(Id::Radios, 0),
                VPN => Nav::Go(Id::Vpn, 0),
                POWER => Nav::Go(Id::Power, 0),
                COMPUTERS => Nav::Go(Id::Computers, 0),
                SECURITY if cx.sys.lock_style() != crate::services::LockStyle::Off => Nav::Go(Id::Pin, what::SECURITY),
                i => Nav::Go(Id::SettingsPage, i),
            };
        }
        let mut bar = ui.bar();
        if bar.left(Button::new(s.find).icon(&icons::FIND)) {
            nav = Nav::Go(Id::Find, 0);
        }
        if bar.pop(s.device) {
            nav = Nav::Go(Id::SettingsPage, UPDATES + 1);
        }
        nav
    }

    fn save(&self) -> Resume {
        save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = restore_list(r);
    }
}

/// What a row changes.
#[derive(Clone, Copy)]
enum What {
    Switch(Pref),
    Flag(Flag),
    Slider(Level),
    Percent(Pref),
    Choice(Pref),
    Date,
    Time,
    Zone,
    /// The owner's picture on the lock page, if there is one.
    LockPicture,
    Do(Action),
    Open(Id, u32),
}

impl What {
    /// Whether anything happens when it is changed.
    fn is_built(self, cx: &Cx<'_>) -> bool {
        match self {
            Self::Switch(p) | Self::Percent(p) | Self::Choice(p) => cx.sys.built(Feature::Pref(p)),
            Self::Flag(f) => cx.sys.built(Feature::Flag(f)),
            Self::Do(a) => cx.sys.built(Feature::Act(a)),
            Self::LockPicture => cx.sys.has_lock_picture(),
            Self::Slider(_) | Self::Date | Self::Time | Self::Zone | Self::Open(..) => true,
        }
    }
}

/// The rows of a page, each beside its words.
fn rows(s: &'static Strings, page: u32) -> (&'static [Item], &'static [What]) {
    use What::{Choice, Date, Do, Open, Percent, Slider, Switch, Time};
    match page {
        DISPLAY => (
            &s.display,
            &[
                Slider(Level::ScreenLight),
                Choice(Pref::LightTime),
                What::Flag(Flag::Night),
                Choice(Pref::Movement),
                Choice(Pref::RowSize),
                Do(Action::Clean),
            ],
        ),
        SOUND => (
            &s.sound,
            &[
                Slider(Level::Volume),
                What::Flag(Flag::Silent),
                Switch(Pref::Vibrate),
                Choice(Pref::MessageSound),
                Choice(Pref::AlarmSound),
                Choice(Pref::Recordings),
                Choice(Pref::Model),
            ],
        ),
        KEYS => (
            &s.keys,
            &[
                Choice(Pref::HoldTime),
                Choice(Pref::RepeatTime),
                Switch(Pref::EnterSends),
                Choice(Pref::KeyLight),
                Switch(Pref::RaiseToWake),
                Choice(Pref::KeyLayout),
            ],
        ),
        SECURITY => (
            &s.security,
            &[
                Open(Id::LockSetup, 0),
                Choice(Pref::LockAfter),
                Switch(Pref::LockNews),
                Switch(Pref::EraseVault),
                Choice(Pref::LockVault),
                What::LockPicture,
            ],
        ),
        TIME => {
            (&s.time, &[Choice(Pref::TimeFrom), Date, Time, What::Zone, Switch(Pref::Hours24), Choice(Pref::WeekStart)])
        }
        LANGUAGE => (
            &s.language,
            &[
                // One language so far: it can be seen, not changed.
                Open(Id::SettingsPage, LANGUAGE),
                Choice(Pref::Units),
                Choice(Pref::DecimalSign),
                Choice(Pref::Region),
            ],
        ),
        ACCESS => (
            &s.access,
            &[
                Switch(Pref::RowSize),
                Switch(Pref::LessMovement),
                Switch(Pref::Speech),
                Percent(Pref::SpeechVolume),
                Percent(Pref::SpeechRate),
                Choice(Pref::HoldTime),
            ],
        ),
        _ => (&[], &[]),
    }
}

/// Question ids.
const FORMAT: u32 = 0;
const EJECT: u32 = 1;
/// The second question, after [`FORMAT`].
const FORMAT_SURE: u32 = 3;
const REGION: u32 = 100;

/// Argument: the page, as its place in `Strings::pages`.
#[derive(Default)]
pub struct SettingsPage {
    page: u32,
    /// The row whose choices are open.
    row: usize,
    /// The day that was chosen while nobody knew the time: the hour comes
    /// next, and only both set the clock.
    day: Option<Day>,
    /// The update that the owner is asked about.
    build: u32,
}

impl SettingsPage {
    fn table(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (items, whats) = rows(cx.s, self.page);
        let mut y = CONTENT.y;
        for (i, (item, what)) in items.iter().zip(whats).enumerate() {
            if !what.is_built(cx) {
                continue;
            }
            let r = Rect::new(0, y, SCREEN.w, ROW);
            let base = Row::new(item.name).second(item.note);
            if y == CONTENT.y {
                ui.autofocus();
            }
            y += ROW;
            match *what {
                What::Slider(Level::ScreenLight) if light_name(cx).is_none() => {
                    draw_row(&mut ui.c, r, &base.value(cx.s.not_there), false);
                }
                What::Slider(Level::Volume) if !cx.sys.has(Part::Audio) => {
                    draw_row(&mut ui.c, r, &base.value(cx.s.not_there), false);
                }
                What::Slider(l) => {
                    let mut v = cx.sys.level(l);
                    let light = light_name(cx).filter(|_| l == Level::ScreenLight);
                    if slider(ui, r, &Row::new(light.unwrap_or(item.name)).second(item.note), &mut v) {
                        set_level(cx, l, v);
                    }
                }
                What::Percent(p) => {
                    let mut v = cx.sys.pref(p);
                    if slider(ui, r, &base, &mut v) {
                        cx.sys.set_pref(p, v);
                    }
                }
                What::Switch(p) => {
                    let on = cx.sys.pref(p) != 0;
                    let few = p == Pref::Vibrate && !cx.planned();
                    let base = if few { base.second(cx.s.vibrate_note) } else { base };
                    if ui.row(r, &base.toggle(on)).clicked {
                        // With the count full already the next slip, or a
                        // restart, would erase everything.
                        if p == Pref::EraseVault && !on && cx.sys.tries().wrong >= ERASE_AFTER {
                            return Nav::Go(Id::Pin, super::pin::what::SECURITY);
                        }
                        cx.sys.set_pref(p, i32::from(!on));
                        if p == Pref::Vibrate && is_missed(cx.sys) {
                            cx.toast(cx.s.missed_all);
                        }
                    }
                }
                What::LockPicture => {
                    if ui.row(r, &base.toggle(true)).clicked {
                        cx.sys.drop_lock_picture();
                        cx.toast(cx.s.lock_picture_gone);
                    }
                }
                What::Flag(f) => {
                    let on = cx.sys.flag(f);
                    if ui.row(r, &base.toggle(on)).clicked {
                        cx.sys.set_flag(f, !on);
                    }
                }
                What::Choice(p) => {
                    let on = if p == Pref::Movement { movement(cx.sys) as usize } else { cx.sys.pref(p) as usize };
                    let info = cx.sys.info(Info::ClockSet);
                    let base = match p {
                        Pref::TimeFrom => base.second(&info),
                        Pref::Recordings => base.second(cx.s.record_sizes.get(on).copied().unwrap_or("")),
                        _ => base,
                    };
                    if ui.row(r, &base.value(item.options.get(on).copied().unwrap_or(""))).clicked {
                        self.row = i;
                        choose(cx, 0, item.options, Some(on));
                    }
                }
                What::Date => {
                    let now = cx.sys.now();
                    let known = cx.sys.knows_time();
                    let v: Str<24> =
                        if known { text!("{} {}", cx.s.short_date(&now), now.year) } else { cx.s.not_set.into() };
                    if ui.row(r, &base.value(&v)).clicked {
                        return set(cx, Nav::Go(Id::PickDay, cx.first_day().cast_unsigned()));
                    }
                }
                What::Time => {
                    let now = cx.sys.now().minutes() as u16;
                    let v = if cx.sys.knows_time() { cx.clock(now) } else { cx.s.not_set.into() };
                    if ui.row(r, &base.value(&v)).clicked {
                        // An hour alone makes no time.
                        if !cx.sys.knows_time() {
                            return set(cx, Nav::Go(Id::PickDay, cx.first_day().cast_unsigned()));
                        }
                        return set(cx, Nav::Go(Id::PickTime, super::pick::one_time(now)));
                    }
                }
                What::Zone => {
                    let zone = zones::zone(cx.sys.pref(Pref::Zone));
                    let base = if zone == Zone::Utc { base.second(cx.s.zone_none) } else { base };
                    if ui.row(r, &base.value(&zones::city(zone)).chevron()).clicked {
                        return Nav::Go(Id::Zone, 0);
                    }
                }
                What::Do(a) => {
                    if ui.row(r, &base.chevron()).clicked {
                        cx.sys.act(a);
                    }
                }
                What::Open(Id::SettingsPage, _) => {
                    _ = ui.row(r, &base.value(item.options.first().copied().unwrap_or("")));
                }
                What::Open(id, arg) => {
                    let how = cx.sys.info(Info::Lock);
                    let base = if how.is_empty() { base } else { base.second(&how) };
                    if ui.row(r, &base.chevron()).clicked {
                        return Nav::Go(id, arg);
                    }
                }
            }
        }
        if self.page == SOUND && cx.sys.built(Feature::Request(Request::TrySound)) {
            if ui.bar().left(cx.s.try_it) {
                cx.sys.request(Request::TrySound);
            }
        } else {
            _ = ui.bar();
        }
        Nav::Stay
    }

    fn storage(ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let mut y = CONTENT.y + 8;
        let card_use = cx.sys.card_use();
        for (i, (name, space)) in
            [(s.card, cx.sys.card_space()), (s.inside, Some(cx.sys.inner_space()))].into_iter().enumerate()
        {
            let Space { free, all } = space.unwrap_or_default();
            let line: Str<40> = match space {
                _ if i == 0 && card_use == CardUse::Closing => s.working.into(),
                _ if i == 0 && card_use == CardUse::Out => s.ejected.into(),
                _ if i == 0 && card_use == CardUse::Formatting => s.formatting.into(),
                _ if i == 0 && card_use == CardUse::Unreadable => s.unreadable.into(),
                Some(_) => text!("{} {} {}", kb(free), s.free_of[0], kb(all)),
                None if cx.sys.has(Part::Card) => "…".into(),
                None => s.free_of[1].into(),
            };
            ui.c.label(8, y, 224, name, &UI_BOLD, Ink::Black);
            ui.c.label_right(232, y + 1, 224, &line, &SMALL, Ink::Black);
            draw_progress(&mut ui.c, Rect::new(8, y + 16, 224, 9), all.saturating_sub(free) as i32, all as i32);
            y += 36;
        }
        ui.c.hline(0, 100, SCREEN.w);
        // Without the rows if nobody has counted, as on the device today.
        let counted = (0..s.stores.len()).any(|i| cx.sys.used(i).is_some());
        for (i, name) in s.stores.iter().enumerate().filter(|_| counted) {
            let used = cx.sys.used(i).map_or("–".into(), kb);
            let r = Rect::new(0, 101 + i as i32 * ROW_COMPACT, SCREEN.w, ROW_COMPACT);
            draw_row(&mut ui.c, r, &Row::new(name).value(&used), false);
        }
        let note = match card_use {
            CardUse::Out => s.ejected_note,
            CardUse::Unreadable => s.format_note,
            _ => s.storage_page_note,
        };
        let y = if counted { 230 } else { 110 };
        ui.c.prose((8, y), 224, 13, note, &SMALL, Ink::Black, if cx.sys.trash_on_card() > 0 { 0 } else { BAR_TOP - 3 });
        let trash = cx.sys.trash_on_card();
        if trash > 0 {
            let used = kb(u32::try_from(trash.div_ceil(1000)).unwrap_or(u32::MAX));
            ui.c.label(
                8,
                y + 30,
                224,
                &text!("{}: {used} {}", s.trash, s.trash_on_card) as &Str<48>,
                &SMALL,
                Ink::Black,
            );
        }
        // How full it is can take a while to find out, and nobody waits for that.
        let card = cx.sys.has(Part::Card);
        let make = |label| match card_use {
            CardUse::Closing | CardUse::Formatting => Button::new(label).disabled(s.working),
            CardUse::Unreadable if label == s.format => Button::new(label),
            _ if !card => Button::new(label).disabled(s.free_of[1]),
            _ => Button::new(label),
        };
        let mut bar = ui.bar();
        let built = |cx: &Cx<'_>, r| cx.sys.built(Feature::Request(r));
        if card_use == CardUse::Out {
            if bar.left(Button::new(s.use_card).enter()) {
                cx.sys.request(Request::UseCard);
            }
        } else if card_use != CardUse::Unreadable && built(cx, Request::EjectCard) && bar.left(make(s.eject)) {
            match card_use {
                CardUse::Open => {
                    cx.ask(Question {
                        id: EJECT,
                        head: s.eject_head,
                        body: s.eject_ask.into(),
                        icon: None,
                        yes: s.eject,
                    });
                }
                CardUse::Held(why) => cx.toast(why),
                _ => cx.sys.request(Request::EjectCard),
            }
        }
        if card_use != CardUse::Out && built(cx, Request::FormatCard) && bar.left(make(s.format)) {
            let (head, body, yes) = (s.format_head, s.format_ask.into(), s.format_yes);
            match card_use {
                CardUse::Held(why) => cx.toast(why),
                _ => cx.ask(Question { id: FORMAT, head, body, icon: Some(&icons::ALERT), yes }),
            }
        }
        if bar.right(s.trash) { Nav::Go(Id::Trash, 0) } else { Nav::Stay }
    }

    fn about(ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        head(ui, cx, &cx.sys.info(Info::Model));
        for (i, name) in s.parts.iter().enumerate() {
            let Some(p) = cx.sys.part(i) else { continue };
            let y = 77 + i as i32 * ROW_COMPACT;
            ui.c.image(6, y + 4, if p.found { &icons::CHECK } else { &icons::REMOVE }, Ink::Black);
            let chip = if p.found { p.chip.as_str() } else { s.not_fitted };
            ui.c.label_ends((28, 232), y + 8, [name, chip], [&UI, &SMALL], Ink::Black);
            ui.c.dots(8, y + ROW_COMPACT - 1, 224, Ink::Black);
        }
        let mut bar = ui.bar();
        let licences = bar.left(s.licences);
        if bar.right(s.hardware_test) {
            return Nav::Go(Id::HardwareTest, 0);
        }
        if licences { Nav::Go(Id::Licences, 0) } else { Nav::Stay }
    }
}

/// Before the clock is set by hand the zone must be known, or the time would
/// jump when it is.
fn set(cx: &Cx<'_>, to: Nav) -> Nav {
    if zones::is_open(cx.sys.pref(Pref::Zone)) { Nav::Go(Id::Zone, 0) } else { to }
}

fn kb(n: u32) -> Str<12> {
    size(u64::from(n) * 1000)
}

fn slider(ui: &mut Ui<'_>, r: Rect, row: &Row<'_>, v: &mut i32) -> bool {
    if ui.c.is_large() {
        // Large words end before the slider.
        draw_row(&mut ui.c, Rect { w: 112, ..r }, &row.last(), false);
        ui.c.dots(8, r.bottom() - 1, 224, Ink::Black);
    } else {
        draw_row(&mut ui.c, r, row, false);
    }
    ui.slider(108, r.y + 9, 124, v, 100)
}

/// The system's name and one line below it.
pub(super) fn head(ui: &mut Ui<'_>, cx: &Cx<'_>, info: &str) {
    ui.c.image(8, 32, &icons::HAND_32, Ink::Black);
    ui.c.text(50, 34, &text!("{} {}", cx.s.home, cx.sys.version()) as &Str<32>, &HEAD, Ink::Black);
    ui.c.label(50, 54, 182, info, &SMALL, Ink::Black);
    ui.c.hline(0, 76, SCREEN.w);
}

impl Screen for SettingsPage {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.page = arg;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(match self.page {
            SOUND => s.sound_title,
            LANGUAGE => s.language_title,
            i => s.pages.get(i as usize).copied().unwrap_or(""),
        });
        match self.page {
            STORAGE => return Self::storage(ui, cx),
            UPDATES => super::update::view(ui, cx, &mut self.build),
            i if i > UPDATES => return Self::about(ui, cx),
            _ => return self.table(ui, cx),
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let s = cx.s;
        match m {
            Message::Chosen(v) => match rows(s, self.page).1.get(self.row) {
                // "Off" is the other switch. The pace stays for later.
                Some(What::Choice(Pref::Movement)) => {
                    let off = Movement::Pages as i32;
                    cx.sys.set_pref(Pref::LessMovement, i32::from(i32::from(v) == off));
                    if i32::from(v) != off {
                        cx.sys.set_pref(Pref::Movement, v.into());
                    }
                }
                // Transmitting under the wrong rules can be an offence.
                Some(What::Choice(Pref::Region)) => cx.ask(Question {
                    id: REGION + u32::from(v),
                    head: s.region_head,
                    body: s.region_ask.into(),
                    icon: Some(&icons::ALERT),
                    yes: s.region_yes,
                }),
                Some(What::Choice(p)) => cx.sys.set_pref(*p, v.into()),
                _ => {}
            },
            Message::Confirmed(FORMAT) => {
                let body = match cx.sys.card_space() {
                    Some(Space { free, all }) => text!("{} {}", kb(all.saturating_sub(free)), s.format_used),
                    None => s.format_unknown.into(),
                };
                let icon = Some(&icons::ALERT);
                cx.ask(Question { id: FORMAT_SURE, head: s.format_sure, body, icon, yes: s.format_sure_yes });
            }
            Message::Confirmed(FORMAT_SURE) => cx.sys.request(Request::FormatCard),
            Message::Confirmed(EJECT) => cx.sys.request(Request::EjectCard),
            Message::Confirmed(super::update::INSTALL) => cx.sys.request(Request::InstallUpdate(self.build)),
            Message::Confirmed(id) => cx.sys.set_pref(Pref::Region, id.saturating_sub(REGION) as i32),
            Message::Reply(r) => {
                let now = cx.sys.now().moment();
                let new = match r {
                    Reply::Day(day) if !cx.sys.knows_time() => {
                        self.day = Some(day);
                        return Nav::Go(Id::PickTime, super::pick::one_time(720));
                    }
                    Reply::Time { from, .. } => {
                        let day = self.day.take().filter(|_| !cx.sys.knows_time());
                        Moment { day: day.unwrap_or(now.day), minute: from }
                    }
                    Reply::Day(day) => Moment { day, ..now },
                    Reply::NoDay | Reply::Done | Reply::Chosen(_) => return Nav::Stay,
                };
                cx.sys.set_clock(DateTime::at(new));
                cx.sys.set_pref(Pref::TimeFrom, 2);
            }
            _ => {}
        }
        Nav::Stay
    }
}
