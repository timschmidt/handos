//! `02-launcher` and `r20-launcher`: every app, four in a row. Programs in
//! Rune stand behind the others, in the order in which they were made.

use super::Id;
use super::terminal::page_of_link;
use crate::screen::{Cx, Message, Nav, Resume, Screen};
use crate::services::{Feature, Part, Program, unread};
use crate::strings::{EN, Strings, starts_with};
use core::ops::Deref;
use hand_ui::font::{SMALL, SMALL_BOLD, UI};
use hand_ui::tokens::layout::{LAUNCHER_CELL_H as CELL_H, LAUNCHER_CELL_W as CELL_W};
use hand_ui::{
    Button, CONTENT, Canvas, Dir, Extent, Gesture, Image, Ink, Key, Maker, Menu, Mode, Point, Rect, Str, Told, Ui,
    draw_scrollbar, icons, text,
};

/// An app: its picture, its category (an index into `Strings::categories`),
/// its first screen if it is built, and the part it cannot do without.
struct App {
    icon: &'static Image,
    category: usize,
    screen: Option<Id>,
    needs: Option<Part>,
}

const fn app(icon: &'static Image, category: usize, screen: Option<Id>, needs: Option<Part>) -> App {
    App { icon, category, screen, needs }
}

/// In the order of `Strings::apps`.
static APPS: [App; 20] = [
    app(&icons::APP_CALENDAR, 1, Some(Id::Calendar), None),
    app(&icons::APP_CONTACTS, 1, Some(Id::Contacts), None),
    app(&icons::APP_TASKS, 1, Some(Id::Tasks), None),
    app(&icons::APP_NOTES, 1, Some(Id::Notes), None),
    app(&icons::APP_MESSAGES, 2, Some(Id::Messages), None),
    app(&icons::APP_PHONE, 2, Some(Id::Phone), Some(Part::Modem)),
    app(&icons::APP_PICTURES, 4, Some(Id::Pictures), None),
    app(&icons::APP_MAPS, 3, Some(Id::Maps), None),
    app(&icons::APP_TERMINAL, 3, Some(Id::Hosts), None),
    app(&icons::APP_FILES, 3, Some(Id::Files), None),
    app(&icons::APP_MUSIC, 4, Some(Id::Music), Some(Part::Music)),
    app(&icons::APP_RECORDER, 4, Some(Id::Recorder), None),
    app(&icons::APP_READER, 4, Some(Id::Books), None),
    app(&icons::APP_CALCULATOR, 3, Some(Id::Calculator), None),
    app(&icons::APP_CLOCK, 1, Some(Id::Clock), None),
    app(&icons::APP_VAULT, 3, Some(Id::Vault), None),
    app(&icons::APP_SETTINGS, 3, Some(Id::Settings), None),
    app(&icons::APP_SCOPE, 3, Some(Id::Sensors), None),
    app(&icons::APP_GAMES, 4, Some(Id::Games), None),
    app(&icons::APP_RUNE, 3, Some(Id::Projects), None),
];

/// Numbers of apps from here on are programs in Rune: this and their id.
const PROGRAM: usize = 1000;
/// The most that the launcher shows.
const SHOWN: usize = 64;

/// The app that a screen belongs to; none for the system's own.
pub fn app_of(id: Id, arg: u32) -> Option<usize> {
    #[allow(clippy::enum_glob_use)]
    use Id::*;
    let first = match id {
        RuneApp | Stopped => return Some(PROGRAM + arg as usize),
        NewProject | Samples | RenameProject | Versions | Code | GoTo | Output | Console | Reference | RefModule
        | RefPage | AddApp | PickIcon | IconEdit | AppPage | AppAccess | Received => Projects,
        EventEdit | EventRepeat => Calendar,
        WakeEdit => Clock,
        ContactCard | ContactEdit | ContactShare => Contacts,
        TaskEdit | TaskRepeat => Tasks,
        NoteEdit => Notes,
        Conversation | Letter | LetterPicture | Nodes | Channel | ChannelAdd | MeshLink | MeshNode | Post | WriteTo => {
            Messages
        }
        InCall | SimPin => Phone,
        Picture | SendPicture => Pictures,
        Library | Shelf | Queue | ToPlaylist | Lyrics => Music,
        Page | Contents => Books,
        // Files opens one too.
        TrackShow => Maps,
        Terminal | HostEdit | HostFiles => Hosts,
        Secret | SecretEdit => Vault,
        Game | GameRules | GameScores | GameHelp => Games,
        SettingsPage | Licences | Licence | HardwareTest | HardwareStep | Radios | MeshRadio | Wifi | Vpn | VpnEdit
        | VpnFiles | VpnOpened | Power | PowerUse | PowerLoads | PowerPast | LockSetup | Recovery => Settings,
        id => id,
    };
    APPS.iter().position(|a| a.screen == Some(first))
}

/// The id of an app that is a program in Rune.
pub fn program(app: usize) -> Option<u32> {
    app.checked_sub(PROGRAM).map(|id| id as u32)
}

/// Its picture, 32 by 32.
pub fn draw_icon(c: &mut Canvas<'_>, cx: &Cx<'_>, app: usize, x: i32, y: i32, ink: Ink) {
    if let Some(id) = program(app) {
        draw_tile(c, x, y, &cx.sys.program_by(id).unwrap_or_default(), ink);
    } else {
        c.image(x, y, APPS.get(app).map_or(&icons::APP_APPS, |a| a.icon), ink);
    }
}

/// The picture of a program: its own, or the tile with the diamond. One from
/// someone else has a person in the corner, as it may look like another app.
pub fn draw_tile(c: &mut Canvas<'_>, x: i32, y: i32, p: &Program, ink: Ink) {
    match &p.icon {
        Some(im) => crate::workshop::draw_icon(c, x, y, im, ink),
        None => c.image(x, y, &icons::APP_RUNEAPP, ink),
    }
    if p.foreign {
        c.fill(Rect::new(x + 17, y + 17, 17, 17), ink.flip());
        c.image(x + 18, y + 18, &icons::PERSON, ink);
    }
}

/// What the title bar says of a program. One that is gone is nobody's.
pub fn maker(cx: &Cx<'_>, id: u32) -> Maker {
    if cx.sys.program_by(id).is_none_or(|p| p.foreign) { Maker::Other(cx.s.app_of_others) } else { Maker::Owner }
}

pub fn name(cx: &Cx<'_>, app: usize) -> Str<24> {
    match program(app) {
        Some(id) => cx.sys.program_by(id).map_or(Str::new(), |p| p.name),
        None => cx.s.apps.get(app).copied().unwrap_or("").into(),
    }
}

/// The first screen of the app with this name in the launcher, in the language
/// of `s` or in English, which a program may know only; programs in Rune are
/// not among them.
pub fn by_name(name: &str, s: &Strings, has: impl Fn(Part) -> bool) -> Option<(Id, u32)> {
    let is = |n: &str| n.chars().flat_map(char::to_lowercase).eq(name.trim().chars().flat_map(char::to_lowercase));
    let (app, _) = APPS.iter().zip(&EN.apps).chain(APPS.iter().zip(&s.apps)).find(|a| is(a.1))?;
    Some((app.screen.filter(|_| app.needs.is_none_or(has))?, 0))
}

/// The app's first screen.
pub fn screen(app: usize) -> Option<(Id, u32)> {
    match program(app) {
        Some(id) => Some((Id::RuneApp, id)),
        None => APPS.get(app).and_then(|a| a.screen).map(|id| (id, 0)),
    }
}

/// Calls `hit` with number, name and category of the first `most` apps that
/// have a word which starts with `what`. Programs in Rune are apps like others.
pub fn find(cx: &Cx<'_>, what: &str, most: usize, hit: &mut dyn FnMut(usize, Str<24>, &'static str)) {
    if what.is_empty() {
        return;
    }
    let mut left = most;
    let shown = Launcher::default().shown(cx);
    for app in shown.into_iter().flatten() {
        let name = name(cx, app);
        let mut words = name.char_indices().filter(|(i, _)| !name[..*i].ends_with(char::is_alphanumeric));
        if left > 0 && words.any(|(i, _)| starts_with(&name[i..], what)) {
            left -= 1;
            let category = match program(app) {
                Some(id) => cx.sys.program_by(id).map_or(0, |p| p.category.into()),
                None => APPS.get(app).map_or(0, |a| a.category),
            };
            hit(app, name, cx.s.categories.get(category).copied().unwrap_or(""));
        }
    }
}

/// Rows that fit.
const ROWS: usize = 4;

/// Apps in a row, and the width of each: fewer where the names are large. They
/// end before the scroll bar.
fn columns(ui: &Ui<'_>) -> (usize, i32) {
    if ui.c.is_large() { (3, 78) } else { (4, CELL_W) }
}

/// Letters typed one after the other look up a name.
#[derive(Clone, Copy, Debug, Default)]
pub struct LookUp {
    typed: Str<16>,
    last: u64,
}

impl LookUp {
    /// Adds a letter; the first of `count` names that starts with what was
    /// typed. After a pause, or when nothing fits, the word starts again.
    pub fn letter<N: Deref<Target = str>>(
        &mut self,
        c: char,
        now: u64,
        count: usize,
        name: impl Fn(usize) -> N,
    ) -> Option<usize> {
        const PAUSE_MS: u64 = 1200;
        if now.saturating_sub(self.last) > PAUSE_MS {
            self.typed.clear();
        }
        self.last = now;
        self.typed.push(c);
        let find = |typed: &str| (0..count).find(|i| starts_with(&name(*i), typed));
        find(&self.typed).or_else(|| {
            self.typed.clear();
            self.typed.push(c);
            find(&self.typed)
        })
    }
}

#[derive(Default)]
pub struct Launcher {
    category: usize,
    /// The app that had the focus.
    last: usize,
    /// Apps in a row as they were drawn, or 0. Large text has fewer.
    columns: u8,
    /// The first row shown, and whether an app has the focus.
    top: usize,
    on_app: bool,
    /// Where a finger began to move the rows, and the first one then.
    pulled: Option<(i32, usize)>,
    look_up: LookUp,
}

impl Launcher {
    fn shown(&self, cx: &Cx<'_>) -> [Option<usize>; SHOWN] {
        let mut out = [None; SHOWN];
        let is_in = |c: usize| self.category == 0 || c == self.category;
        let built_in = APPS.iter().enumerate();
        let built_in = built_in
            .filter(|(_, a)| {
                is_in(a.category)
                    && a.screen.map_or(cx.planned(), |id| cx.sys.built(Feature::App(id)))
                    && a.needs.is_none_or(|p| cx.sys.has(p))
            })
            .map(|(i, _)| i);
        let programs = (0..cx.sys.programs()).filter_map(|i| cx.sys.program(i));
        let programs = programs.filter(|p| p.in_launcher && is_in(p.category.into())).map(|p| PROGRAM + p.id as usize);
        let mut count = 0;
        for (slot, i) in out.iter_mut().zip(built_in.chain(programs)) {
            *slot = Some(i);
            count += 1;
        }
        // The list of programs changes its order with every change of one.
        out[..count].sort_unstable();
        out
    }

    /// The rows follow a finger, each once it is nearer to its next place, as
    /// far down as `most`. A quick one leads on, and sideways to the next
    /// category.
    fn pull(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, most: usize) {
        let is_upright = |from: Point, at: Point| at.y.abs_diff(from.y) >= at.x.abs_diff(from.x);
        let most = most as i32;
        // The row on top and the one that it would be without an end.
        let follow = |(y, top): (i32, usize), at: Point| {
            let way = y - at.y;
            let want = top as i32 + (way.abs() + CELL_H / 2) / CELL_H * way.signum();
            (want.clamp(0, most) as usize, want)
        };
        match ui.gesture(CONTENT) {
            Some(Gesture::Down(_)) => self.pulled = None,
            Some(Gesture::Drag { from, at, .. })
                if !ui.is_calm() && (self.pulled.is_some() || is_upright(from, at)) =>
            {
                ui.take();
                let held = *self.pulled.get_or_insert((from.y, self.top));
                let (top, want) = follow(held, at);
                self.top = top;
                if want != top as i32 {
                    // Who turns round at an end need not go back all the way.
                    self.pulled = Some((at.y, top));
                }
            }
            Some(Gesture::Drop { from, at, swipe }) => {
                ui.take();
                let pulled = self.pulled.take();
                let held = pulled.unwrap_or((from.y, self.top));
                let (top, _) = follow(held, at);
                match swipe {
                    Some(Dir::Left) if pulled.is_none() => self.turn(cx, 1),
                    Some(Dir::Right) if pulled.is_none() => self.turn(cx, cx.s.categories.len() - 1),
                    Some(Dir::Up) => self.top = (held.1 + ROWS - 1).max(top),
                    Some(Dir::Down) => self.top = held.1.saturating_sub(ROWS - 1).min(top),
                    _ if pulled.is_some() || is_upright(from, at) => self.top = top,
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn turn(&mut self, cx: &Cx<'_>, by: usize) {
        let n = cx.s.categories.len();
        (self.category, self.top) = ((self.category + by) % n, 0);
    }
}

fn badge(ui: &mut Ui<'_>, x: i32, y: i32, count: u32) {
    let r = Rect::new(x + 37, y + 3, 17, 17);
    ui.c.disc(r, Ink::Black);
    ui.c.ring(r, 2, Ink::White);
    let n: Str<4> = if count > 9 { "9+".into() } else { text!("{count}") };
    ui.c.text_centre(x + 45, y + 7, &n, &SMALL_BOLD, Ink::White);
}

impl Screen for Launcher {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        ui.title(cx.s.home);
        let mut nav = Nav::Stay;
        let shown = self.shown(cx);
        let count = shown.iter().flatten().count();
        let nth = |k: usize| shown.get(k).copied().flatten().map_or(Str::new(), |i| name(cx, i));
        let mut jump = ui.typed().and_then(|c| self.look_up.letter(c, ui.now, count, nth));
        // More apps than fit: rows scroll when an arrow leaves the last one.
        let (columns, w) = columns(ui);
        let rows = count.div_ceil(columns);
        let at = shown.iter().position(|i| *i == Some(self.last)).unwrap_or(0);
        let before = usize::from(core::mem::replace(&mut self.columns, columns as u8));
        if before != columns && before > 0 {
            // The same apps stay in sight, and the same one chosen.
            self.top = self.top * before / columns;
            jump = jump.or(self.on_app.then_some(at));
        }
        if self.on_app && at / columns + 1 < rows && ui.key(Key::Down) {
            jump = Some((at + columns).min(count - 1));
        } else if self.on_app && at >= columns && ui.key(Key::Up) {
            jump = Some(at - columns);
        }
        self.pull(ui, cx, rows.saturating_sub(ROWS));
        if let Some(k) = jump {
            self.top = self.top.clamp((k / columns + 1).saturating_sub(ROWS), k / columns);
        }
        self.top = self.top.min(rows.saturating_sub(ROWS));
        self.on_app = false;
        for (k, i) in shown.iter().flatten().enumerate() {
            if !(self.top..self.top + ROWS).contains(&(k / columns)) {
                continue;
            }
            let (x, y) = ((k % columns) as i32 * w, CONTENT.y + (k / columns - self.top) as i32 * CELL_H);
            let r = Rect::new(x, y, w, CELL_H);
            if *i == self.last || shown.iter().flatten().all(|i| *i != self.last) {
                ui.autofocus();
            }
            let hit = ui.target_in(r, r);
            if jump == Some(k) {
                ui.focus_here();
            }
            if hit.focused || jump == Some(k) {
                (self.last, self.on_app) = (*i, true);
            }
            let ink = if hit.lit { Ink::White } else { Ink::Black };
            if hit.lit {
                let edge = if ui.c.is_large() { 1 } else { 2 };
                ui.c.round(Rect::new(x + edge, y + 2, w - 2 * edge, 62), 5, Ink::Black);
            }
            draw_icon(&mut ui.c, cx, *i, x + (w - 32) / 2, y + 8, ink);
            let label = name(cx, *i);
            if ui.c.is_large() {
                // Three of them leave room for the letters of a list.
                if UI.width(&label) <= w - 4 {
                    ui.c.label_centre(x + w / 2, y + 47, w - 4, &label, &UI, ink);
                } else if SMALL.width(&label) <= w - 4 {
                    ui.c.text_centre(x + w / 2, y + 48, &label, &SMALL, ink);
                } else {
                    ui.c.text_fit(x + 4, y + 47, w - 8, &label, &UI, ink);
                }
            } else if SMALL.width(&label) <= w - 2 {
                ui.c.text_centre(x + w / 2, y + 48, &label, &SMALL, ink);
            } else {
                ui.c.text_fit(x + 4, y + 48, w - 8, &label, &SMALL, ink);
            }
            let first = screen(*i);
            let news = match program(*i) {
                Some(id) => cx.sys.program_by(id).map_or(0, |p| p.badge.into()),
                None if first == Some((Id::Messages, 0)) => unread(cx.sys),
                None => 0,
            };
            if news > 0 {
                badge(ui, x + (w - CELL_W) / 2, y, news);
            }
            if hit.clicked {
                self.last = *i;
                match first {
                    // An open shell is what one wants to go back to.
                    Some((Id::Hosts, arg)) => nav = Nav::Go(page_of_link(cx).unwrap_or(Id::Hosts), arg),
                    Some((id, arg)) => nav = Nav::Go(id, arg),
                    None => {}
                }
            }
        }
        ui.set_mode(Mode::List);
        let (first, is_end) = (self.top as i32 * CELL_H, self.top + ROWS >= rows);
        let (group, across) = (self.category as u16, columns as u8);
        let part = Extent { group, first, row: CELL_H, across, is_top: self.top == 0, is_end };
        ui.c.tell(CONTENT, |at| Told::View { at, part });
        if rows > ROWS {
            draw_scrollbar(&mut ui.c, CONTENT, self.top as i32, ROWS as i32, rows as i32);
        }
        let mut bar = ui.bar();
        if bar.left(Button::new(cx.s.find).icon(&icons::FIND)) {
            nav = Nav::Go(Id::Find, 0);
        }
        if bar.pop(cx.s.categories.get(self.category).copied().unwrap_or("")) {
            let mut m = Menu::new();
            for (i, name) in cx.s.categories.iter().enumerate() {
                m.choice(name, i as u16, i == self.category);
            }
            cx.choose(m);
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.menu_find, 'F', 0).item(cx.s.settings, 'S', 1).group().item(cx.s.lock, 'L', 2);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(0) => return Nav::Go(Id::Find, 0),
            Message::Command(1) => return Nav::Go(Id::Settings, 0),
            Message::Command(2) => cx.lock(),
            Message::Chosen(i) => (self.category, self.top) = (usize::from(i), 0),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        Resume([self.category as u32, self.last as u32, self.top as u32, self.columns.into(), 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.category, self.last, self.top) = (r.0[0] as usize, r.0[1] as usize, r.0[2] as usize);
        self.columns = r.0[3] as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_look_up_the_first_match() {
        let names = ["Calendar", "Contacts", "Calculator", "Übungen"];
        let mut l = LookUp::default();
        let mut go = |c, now| l.letter(c, now, names.len(), |i| names[i]);
        assert_eq!(go('c', 0), Some(0));
        assert_eq!(go('o', 200), Some(1));
        // "cox" fits nothing: x starts a new word.
        assert_eq!(go('x', 400), None);
        assert_eq!(go('c', 3000), Some(0));
        assert_eq!(go('A', 3100), Some(0));
        assert_eq!(go('l', 3200), Some(0));
        assert_eq!(go('c', 3300), Some(2));
        assert_eq!(go('ü', 9000), Some(3));
        // Without its dots too: they take another key.
        assert_eq!(go('u', 12_000), Some(3));
    }
}
