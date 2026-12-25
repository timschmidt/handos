//! `02-launcher`: every app, four in a row.

use super::Id;
use crate::screen::{Cx, Message, Nav, Resume, Screen};
use crate::services::Part;
use core::ops::Deref;
use hand_ui::font::{SMALL, SMALL_BOLD};
use hand_ui::tokens::layout::{LAUNCHER_CELL_H as CELL_H, LAUNCHER_CELL_W as CELL_W};
use hand_ui::{Button, CONTENT, Dir, Image, Ink, Menu, Mode, Rect, Str, Ui, icons, text};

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
static APPS: [App; 17] = [
    app(&icons::APP_CALENDAR, 1, Some(Id::Calendar), None),
    app(&icons::APP_CONTACTS, 1, None, None),
    app(&icons::APP_TASKS, 1, None, None),
    app(&icons::APP_NOTES, 1, Some(Id::Notes), None),
    app(&icons::APP_MESSAGES, 2, Some(Id::Messages), None),
    app(&icons::APP_PHONE, 2, None, Some(Part::Modem)),
    app(&icons::APP_PICTURES, 4, None, None),
    app(&icons::APP_MAPS, 3, Some(Id::Maps), None),
    app(&icons::APP_TERMINAL, 3, Some(Id::Terminal), None),
    app(&icons::APP_FILES, 3, None, None),
    app(&icons::APP_MUSIC, 4, None, Some(Part::Audio)),
    app(&icons::APP_RECORDER, 4, None, None),
    app(&icons::APP_READER, 4, None, None),
    app(&icons::APP_CALCULATOR, 3, None, None),
    app(&icons::APP_CLOCK, 1, None, None),
    app(&icons::APP_VAULT, 3, None, None),
    app(&icons::APP_SETTINGS, 3, Some(Id::Settings), None),
];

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

/// Without regard to case.
fn starts_with(name: &str, start: &str) -> bool {
    let mut n = name.chars().flat_map(char::to_lowercase);
    start.chars().flat_map(char::to_lowercase).all(|c| n.next() == Some(c))
}

#[derive(Default)]
pub struct Launcher {
    category: usize,
    /// The app that had the focus, as an index into [`APPS`].
    last: usize,
    look_up: LookUp,
}

impl Launcher {
    fn shown(&self, cx: &Cx<'_>) -> [Option<usize>; 16] {
        let mut out = [None; 16];
        let fits =
            |a: &App| (self.category == 0 || a.category == self.category) && a.needs.is_none_or(|p| cx.sys.has(p));
        for (slot, (i, _)) in out.iter_mut().zip(APPS.iter().enumerate().filter(|(_, a)| fits(a))) {
            *slot = Some(i);
        }
        out
    }

    fn turn(&mut self, cx: &Cx<'_>, by: usize) {
        let n = cx.s.categories.len();
        self.category = (self.category + by) % n;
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
        let name = |i: usize| cx.s.apps.get(i).copied().unwrap_or("");
        let nth = |k: usize| shown.get(k).copied().flatten().map_or("", name);
        let jump = ui.typed().and_then(|c| self.look_up.letter(c, ui.now, shown.len(), nth));
        for (k, i) in shown.iter().flatten().enumerate() {
            let Some(app) = APPS.get(*i) else { continue };
            let (x, y) = (k as i32 % 4 * CELL_W, CONTENT.y + k as i32 / 4 * CELL_H);
            let r = Rect::new(x, y, CELL_W, CELL_H);
            if *i == self.last || shown.iter().flatten().all(|i| *i != self.last) {
                ui.autofocus();
            }
            let hit = ui.target_in(r, r);
            if jump == Some(k) {
                ui.focus_here();
            }
            if hit.focused || jump == Some(k) {
                self.last = *i;
            }
            let ink = if hit.lit { Ink::White } else { Ink::Black };
            if hit.lit {
                ui.c.round(Rect::new(x + 2, y + 2, 56, 62), 5, Ink::Black);
            }
            ui.c.image(x + 14, y + 8, app.icon, ink);
            ui.c.text_centre(x + 30, y + 48, name(*i), &SMALL, ink);
            if app.screen == Some(Id::Messages) && cx.sys.unread() > 0 {
                badge(ui, x, y, cx.sys.unread());
            }
            if hit.clicked {
                self.last = *i;
                match app.screen {
                    Some(id) => nav = Nav::Go(id, 0),
                    None => cx.toast(cx.s.not_yet),
                }
            }
        }
        ui.set_mode(Mode::List);
        match ui.swipe(CONTENT) {
            Some(Dir::Left) => self.turn(cx, 1),
            Some(Dir::Right) => self.turn(cx, cx.s.categories.len() - 1),
            _ => {}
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
            Message::Chosen(i) => self.category = usize::from(i),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        Resume([self.category as u32, self.last as u32, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.category, self.last) = (r.0[0] as usize, r.0[1] as usize);
    }
}

/// Stands in for an app that is not built.
#[derive(Default)]
pub struct NotBuilt;

impl Screen for NotBuilt {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        ui.title(cx.s.messages);
        ui.empty(&icons::APP_MESSAGES, cx.s.not_yet, "", None);
        Nav::Stay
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
        // "cou" fits nothing: u starts a new word.
        assert_eq!(go('u', 400), None);
        assert_eq!(go('c', 3000), Some(0));
        assert_eq!(go('A', 3100), Some(0));
        assert_eq!(go('l', 3200), Some(0));
        assert_eq!(go('c', 3300), Some(2));
        assert_eq!(go('ü', 9000), Some(3));
    }
}
