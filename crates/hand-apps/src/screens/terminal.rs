//! `50-terminal` to `53-host-key`: a shell somewhere else, in 40 columns by
//! 21 rows, or on its side; and the hosts to reach it on.

use super::Id;
use super::pin::what;
use crate::screen::{Cx, Gone, Message, Nav, Notice, Question, Reply, Resume, Screen};
use crate::services::{COLUMNS, Feature, HostForm, HostState, Link, Lock, SESSIONS, SessionRow, usual_port};
use hand_ui::font::{SMALL, SMALL_BOLD, TERM6, UI};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    Button, CONTENT, Dialog, Dir, Edit, Gesture, Ink, Input, Key, ListEvent, ListState, Menu, Mode, Rect, Row, SCREEN,
    Str, StripKey, TEXT_ROOM, Ui, draw_row, icons, text,
};

/// The title strip when the device lies on its side.
const STRIP: i32 = 14;
/// Pixels of a drag for each row of the scrollback.
const DRAG: i32 = 12;

/// Opens the vault first if the key of host `i` is in it. True if that is
/// not needed.
fn may_connect(cx: &Cx<'_>, i: usize) -> bool {
    cx.sys.is_open(Lock::Vault) || cx.sys.host_form(i).is_none_or(|h| h.key.is_none())
}

/// Where the session in use is shown.
fn page(cx: &Cx<'_>) -> Id {
    if cx.sys.is_for_files() { Id::HostFiles } else { Id::Terminal }
}

/// Where to go back to, if something is open: to the session in use, or else
/// to another one.
pub fn page_of_link(cx: &mut Cx<'_>) -> Option<Id> {
    if cx.sys.link() != Link::Open {
        let k = cx.sys.session_in_use();
        let other = (0..SESSIONS).find(|k| {
            cx.sys.use_session(*k);
            cx.sys.link() == Link::Open
        });
        if other.is_none() {
            cx.sys.use_session(k);
            return None;
        }
    }
    Some(page(cx))
}

/// A session that is open or about to be, and not in use.
fn other(cx: &Cx<'_>) -> Option<(usize, SessionRow)> {
    let rest = (0..SESSIONS).filter(|k| *k != cx.sys.session_in_use());
    rest.filter_map(|k| Some((k, cx.sys.session(k)?))).find(|s| s.1.is_live)
}

/// Opens host `i` in a session that is free, or says why not.
fn open_host(cx: &mut Cx<'_>, i: usize, files: bool) -> bool {
    let done = if files { cx.sys.open_host_files(i) } else { cx.sys.connect(i) };
    if !done {
        let all = (0..SESSIONS).filter_map(|k| cx.sys.session(k)).filter(|s| s.is_live);
        let taken = files && all.into_iter().any(|s| s.files);
        cx.toast(if taken { cx.s.files_taken } else { cx.s.sessions_taken });
    }
    done
}

/// What to do once the vault is open.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Way {
    Again = 1,
    Shell,
}

/// What both pages of a session do about it and the others.
#[derive(Default)]
pub struct Watch {
    /// Its end was told.
    told: bool,
    /// The vault is being opened for this.
    pending: Option<Way>,
}

mod command {
    pub const SWITCH: u16 = 100;
    pub const SHELL: u16 = 101;
    pub const SNIPPETS: u16 = 102;
    pub const AGAIN: u16 = 103;
    pub const HOSTS: u16 = 104;
    pub const CLOSE: u16 = 105;
}

impl Watch {
    pub fn begin(cx: &Cx<'_>) -> Self {
        Self { told: matches!(cx.sys.link(), Link::Closed(_)), pending: None }
    }

    pub fn save(&self) -> u32 {
        self.pending.map_or(0, |w| w as u32)
    }

    pub fn restore(cx: &mut Cx<'_>, saved: u32) -> Self {
        let mut me = Self::begin(cx);
        let way = [Way::Again, Way::Shell].into_iter().find(|w| *w as u32 == saved);
        if let Some(way) = way.filter(|_| cx.sys.is_open(Lock::Vault)) {
            me.start(cx, way);
        }
        me
    }

    fn start(&mut self, cx: &mut Cx<'_>, way: Way) {
        let done = match (way, cx.sys.host_in_use()) {
            (_, None) => false,
            (Way::Again, _) => {
                cx.sys.reconnect();
                true
            }
            (Way::Shell, Some(i)) => open_host(cx, i, false),
        };
        self.told &= !done;
    }

    pub fn go(&mut self, cx: &mut Cx<'_>, way: Way) -> Nav {
        if !cx.sys.host_in_use().is_none_or(|i| may_connect(cx, i)) {
            self.pending = Some(way);
            return Nav::Go(Id::Pin, what::VAULT);
        }
        let before = page(cx);
        self.start(cx, way);
        self.follow(cx, before)
    }

    /// What has become of the connection. `here`: the page that asks.
    pub fn follow(&mut self, cx: &mut Cx<'_>, here: Id) -> Nav {
        if page(cx) != here {
            return Nav::Replace(page(cx), 0);
        }
        match cx.sys.link() {
            Link::Closed(why) if !self.told => {
                self.told = true;
                cx.toast(if why.is_empty() { cx.s.link_closed } else { &why });
            }
            l if asks(&l) => return Nav::Go(Id::HostAsks, 0),
            _ => {}
        }
        Nav::Stay
    }

    /// The last rows of the menu of both.
    pub fn menu(cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        m.group();
        let other = other(cx);
        match other {
            Some((_, o)) if o.files => {
                m.item(&text!("{} {}", s.to_files_of, o.name) as &Str<40>, 'S', command::SWITCH);
            }
            Some((_, o)) => {
                m.item(&text!("{} {}", s.to_session, o.name) as &Str<40>, 'S', command::SWITCH);
            }
            None => {}
        }
        if cx.sys.is_for_files() {
            if other.is_none() {
                m.item(s.new_session, 'L', command::SHELL);
            }
        } else {
            m.item(s.snippets, 'P', command::SNIPPETS);
        }
        m.item(s.hosts, 'H', command::HOSTS);
        if cx.sys.link() == Link::Open {
            m.item(s.disconnect, 'D', command::CLOSE);
        } else {
            m.item(s.connect_again, 'R', command::AGAIN);
        }
    }

    /// What these rows do.
    pub fn command(&mut self, cx: &mut Cx<'_>, id: u16) -> Nav {
        let here = page(cx);
        match id {
            command::SWITCH => {
                if let Some((k, _)) = other(cx) {
                    cx.sys.use_session(k);
                    *self = Self::begin(cx);
                }
                self.follow(cx, here)
            }
            command::SHELL => self.go(cx, Way::Shell),
            command::SNIPPETS => Nav::Go(Id::Snippets, 0),
            command::AGAIN => self.go(cx, Way::Again),
            command::HOSTS => Nav::Replace(Id::Hosts, 0),
            command::CLOSE => {
                self.told = true;
                cx.sys.disconnect();
                Nav::Replace(Id::Hosts, 0)
            }
            _ => Nav::Stay,
        }
    }
}

#[derive(Default)]
pub struct Terminal {
    wide: bool,
    /// With large letters, and fewer of them.
    large: bool,
    /// Pixels dragged that were not enough for a row.
    rest: i32,
    /// A finger is marking text.
    marking: bool,
    watch: Watch,
}

impl Terminal {
    fn turn(&mut self, cx: &mut Cx<'_>, wide: bool) {
        self.wide = wide;
        self.large = crate::services::large(cx.sys);
        cx.sys.set_wide(wide, self.large);
    }

    /// Where the terminal's picture begins.
    fn top(&self) -> i32 {
        if self.wide { STRIP + 2 } else { CONTENT.y + 3 }
    }

    fn draw_strip(&self, ui: &mut Ui<'_>, cx: &Cx<'_>, state: Option<&str>) {
        let known = cx.sys.knows_time();
        let now = if known { cx.clock(cx.sys.now().moment().minute) } else { cx.s.no_time.into() };
        ui.c.fill(Rect::new(0, 0, SCREEN.h, STRIP), Ink::Black);
        let (columns, rows) = cx.sys.console_size();
        let right: Str<48> = match state {
            Some(s) => s.into(),
            None => text!("{columns} x {rows}   {now}"),
        };
        let end = ui.c.label_right(SCREEN.h - 4, 3, SCREEN.h - 4 - 8, &right, &SMALL, Ink::White);
        ui.c.label(4, 3, end - 12, &cx.sys.name(), &SMALL_BOLD, Ink::White);
    }

    fn scroll(&mut self, cx: &mut Cx<'_>, pixels: i32) {
        let all = self.rest + pixels;
        self.rest = all % DRAG;
        if all / DRAG != 0 {
            cx.sys.scroll_console(all / DRAG);
        }
    }

    /// Hands on what is marked, or all that is to be seen.
    fn copy(cx: &mut Cx<'_>, to: impl FnOnce(&mut Cx<'_>, &str)) {
        let mut text: Str<TEXT_ROOM> = Str::new();
        cx.sys.copy_console(&mut text);
        to(cx, &text);
        text.wipe();
    }

    fn touch(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, area: Rect) -> Nav {
        let top = self.top();
        match ui.gesture(area) {
            // There is no arrow back in the title, so a movement to the
            // right is.
            Some(Gesture::Drop { swipe: Some(Dir::Right), .. }) if !self.marking => {
                ui.take();
                return Nav::Back;
            }
            // A hold marks a word, and moving on marks more.
            Some(Gesture::Hold(p)) => {
                ui.take();
                self.marking = true;
                cx.sys.mark_console(p.x, p.y - top, true);
            }
            Some(Gesture::Drag { at, held: true, .. }) if self.marking => {
                ui.take();
                cx.sys.mark_console(at.x, at.y - top, false);
            }
            Some(Gesture::Lift(_) | Gesture::Drop { .. }) if self.marking => {
                ui.take();
                self.marking = false;
                Self::copy(cx, |_, s| ui.copy(s));
            }
            Some(Gesture::Tap(_)) => {
                ui.take();
                cx.sys.unmark_console();
            }
            Some(Gesture::Drag { held: false, .. }) => {
                if let Some((_, dy)) = ui.pulled(area, None) {
                    self.scroll(cx, dy);
                }
            }
            Some(Gesture::Drop { .. }) => {
                self.rest = 0;
                if let Some((_, dy)) = ui.pulled(area, Some(area.h - DRAG)) {
                    self.scroll(cx, dy);
                    self.rest = 0;
                }
            }
            _ => {}
        }
        Nav::Stay
    }
}

impl Screen for Terminal {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        self.turn(cx, false);
        self.watch = Watch::begin(cx);
    }

    fn save(&self) -> Resume {
        Resume([self.wide.into(), self.watch.save(), 0, 0, 0, 0])
    }

    fn restore(&mut self, cx: &mut Cx<'_>, r: &Resume) {
        self.turn(cx, r.0[0] != 0);
        self.watch = Watch::restore(cx, r.0[1]);
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.name()
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        if crate::services::large(cx.sys) != self.large {
            self.turn(cx, self.wide);
        }
        let link = cx.sys.link();
        let closed = matches!(link, Link::Closed(_));
        if !self.wide {
            ui.title(&cx.sys.name());
        }
        ui.set_mode(Mode::Terminal);
        // Keys that belong to the shell are left alone.
        if let Some(Input::Key(p)) = ui.input()
            && !matches!(
                p.key,
                Key::Leave
                    | Key::Menu
                    | Key::Command(_)
                    | Key::Symbols
                    | Key::QuickPanel
                    | Key::Volume
                    | Key::PowerMenu
            )
        {
            ui.take();
            // What is left can be read. Whoever goes on typing must not find
            // that somewhere else.
            match p.key {
                Key::Enter if closed => return self.watch.go(cx, Way::Again),
                Key::Backspace | Key::Escape if closed => return Nav::Back,
                _ if link != Link::Open => {}
                k => {
                    cx.sys.unmark_console();
                    cx.sys.type_key(k);
                }
            }
        }
        cx.sys.draw_console(&mut ui.c, self.top());
        let state = match link {
            Link::Open => None,
            Link::Closed(_) => Some(s.enter_again),
            _ => Some(s.connecting),
        };
        if self.wide {
            self.draw_strip(ui, cx, state);
        } else if let Some(state) = state {
            let mut bar = ui.bar();
            if !closed {
                _ = bar.left(Button::new(state).disabled(state));
            } else if bar.left(s.connect_again) {
                return self.watch.go(cx, Way::Again);
            }
            if bar.right(s.hosts) {
                return Nav::Replace(Id::Hosts, 0);
            }
        } else {
            match ui.key_strip(cx.ctrl) {
                Some(StripKey::Ctrl) => cx.tap_ctrl(),
                Some(StripKey::Press(k)) => cx.sys.type_key(k),
                None => {}
            }
        }
        let area = if self.wide { ui.screen() } else { CONTENT };
        self.touch(ui, cx, area)
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        let open = matches!(cx.sys.link(), Link::Open);
        m.item(if self.wide { s.upright } else { s.on_its_side }, 'W', 0).item(s.columns, 'K', 2);
        m.item(s.copy, 'C', 3).item(s.paste, 'V', 1);
        if !open {
            m.off(s.link_closed);
        }
        Watch::menu(cx, m);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(0) => self.turn(cx, !self.wide),
            Message::Command(1) => {
                if let Some(t) = cx.tools.as_deref()
                    && !cx.sys.paste_console(&t.clip)
                {
                    cx.toast(cx.s.too_long);
                }
            }
            Message::Command(2) => {
                let (now, mut m) = (cx.sys.console_size().0, Menu::new());
                for (i, (word, n)) in cx.s.columns_of.iter().zip(COLUMNS).enumerate() {
                    m.choice(word, i as u16, n == now);
                }
                cx.choose(m);
            }
            Message::Chosen(i) => {
                self.turn(cx, false);
                cx.sys.set_columns(i.into());
            }
            Message::Command(3) => Self::copy(cx, |cx, s| cx.copy(s)),
            Message::Command(id) => return self.watch.command(cx, id),
            Message::Notice(Notice::Changed) | Message::Reply(Reply::Done) => {
                return self.watch.follow(cx, Id::Terminal);
            }
            _ => {}
        }
        Nav::Stay
    }

    fn is_sideways(&self) -> bool {
        self.wide
    }
}

/// `52-ssh-hosts`.
#[derive(Default)]
pub struct Hosts {
    list: ListState,
    /// The connection was asked for here, and goes on to the terminal.
    waiting: bool,
    /// The vault is being opened for it.
    pending: bool,
    /// What was asked for are the files of the host.
    files: bool,
}

impl Hosts {
    fn connect(&mut self, cx: &mut Cx<'_>, anew: bool) -> Nav {
        let i = self.list.sel();
        if cx.sys.host(i).is_none() {
            return Nav::Stay;
        }
        // One goes back to where one was.
        if !anew && let Some(k) = sessions_of(cx, i).find(|k| cx.sys.session(*k).is_some_and(|s| s.files == self.files))
        {
            cx.sys.use_session(k);
            self.waiting = true;
            return self.follow(cx);
        }
        if has_no_address(cx, i) {
            cx.toast(cx.s.no_address);
            return Nav::Go(Id::HostEdit, i as u32 + 1);
        }
        if !may_connect(cx, i) {
            self.pending = true;
            return Nav::Go(Id::Pin, what::VAULT);
        }
        self.start(cx);
        self.follow(cx)
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.waiting = open_host(cx, self.list.sel(), self.files);
    }

    /// What the connection has come to.
    fn follow(&mut self, cx: &mut Cx<'_>) -> Nav {
        if !self.waiting {
            return Nav::Stay;
        }
        match cx.sys.link() {
            // Back leads home from there: the open terminal is the app now.
            Link::Open => {
                self.waiting = false;
                return Nav::Replace(page(cx), 0);
            }
            Link::Closed(why) => {
                self.waiting = false;
                cx.toast(if why.is_empty() { cx.s.link_closed } else { &why });
            }
            // The row says it.
            Link::Connecting => {}
            _ => return Nav::Go(Id::HostAsks, 0),
        }
        Nav::Stay
    }

    fn command(&mut self, cx: &mut Cx<'_>, id: u16) -> Nav {
        let i = self.list.sel();
        match id {
            0 => return Nav::Go(Id::HostEdit, 0),
            // Also of one that is not reached by SSH.
            4 => {
                for k in sessions_of(cx, i) {
                    cx.sys.use_session(k);
                    cx.sys.disconnect();
                }
            }
            _ if cx.sys.host_form(i).is_none() => {}
            1 => return Nav::Go(Id::HostEdit, i as u32 + 1),
            3 => {
                self.files = true;
                return self.connect(cx, false);
            }
            5 => {
                self.files = false;
                return self.connect(cx, true);
            }
            _ => ask_to_delete(cx, i),
        }
        Nav::Stay
    }
}

/// Those with host `i` that are open or about to be.
fn sessions_of(cx: &Cx<'_>, i: usize) -> impl Iterator<Item = usize> + use<> {
    let is_one = |k: usize| cx.sys.session(k).is_some_and(|s| s.host == i && s.is_live);
    let all: [bool; SESSIONS] = core::array::from_fn(is_one);
    (0..SESSIONS).filter(move |k| all[*k])
}

/// It was not typed yet.
fn has_no_address(cx: &Cx<'_>, i: usize) -> bool {
    cx.sys.host_form(i).is_some_and(|f| f.address.is_empty())
}

/// The key goes with the host and nothing keeps it, so this asks first.
fn ask_to_delete(cx: &mut Cx<'_>, i: usize) {
    let Some(f) = cx.sys.host_form(i) else { return };
    let [a, b] = cx.s.delete_host_ask;
    let name = if f.name.is_empty() { f.address.as_str() } else { &f.name };
    let name: Str<40> = name.into();
    let body = text!("{a}{name}{b}");
    cx.ask(Question { id: i as u32, head: cx.s.delete_host_head, body, icon: Some(&icons::ALERT), yes: cx.s.delete });
}

fn delete_host(cx: &mut Cx<'_>, i: usize) {
    cx.sys.trash_host(i);
    cx.toast_undo(cx.s.host_deleted, Gone::Host);
}

impl Screen for Hosts {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.hosts);
        let count = (0..).take_while(|i| cx.sys.host(*i).is_some()).count();
        let connecting = self.waiting && cx.sys.link() == Link::Connecting;
        let mut go = false;
        if count == 0 {
            ui.empty(&icons::APP_TERMINAL, s.no_hosts, s.no_hosts_why, None);
        } else {
            let event = ui.autofocus().list(CONTENT, 33, count, &mut self.list, |c, r, i, on| {
                let Some(h) = cx.sys.host(i) else { return };
                let mark = match h.state {
                    HostState::Plain => None,
                    HostState::Known => Some(&icons::CHECK),
                    HostState::New => Some(&icons::ALERT),
                    HostState::Connected => Some(&icons::FORWARD),
                };
                let detail = match () {
                    () if on && connecting => s.connecting,
                    () if has_no_address(cx, i) => s.no_address,
                    () => &h.detail,
                };
                draw_row(c, r, &Row::new(&h.name).second(detail).bold().mark(mark), on);
            });
            go = matches!(event, Some(ListEvent::Open(_)));
        }
        let mut bar = ui.bar();
        let connect = Button::new(s.connect);
        go |= bar.left(if count == 0 { connect.disabled(s.no_hosts) } else { connect });
        let can_add = cx.sys.built(Feature::App(Id::HostEdit));
        if can_add && bar.left(s.new) {
            return self.command(cx, 0);
        }
        if can_add && bar.right(s.host_keys) {
            // The third tab holds the keys to log in with.
            return Nav::Go(Id::Vault, 2);
        }
        if go {
            self.files = false;
            return self.connect(cx, false);
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        if cx.sys.built(Feature::App(Id::HostEdit)) {
            m.item(s.new_host_word, 'N', 0);
        }
        if let Some(form) = cx.sys.host_form(self.list.sel()) {
            if cx.sys.built(Feature::App(Id::HostFiles)) && !form.telnet {
                m.item(s.files, 'F', 3);
            }
            if sessions_of(cx, self.list.sel()).next().is_some() {
                m.item(s.new_session, 'L', 5);
            }
            m.item(s.edit, 'E', 1).group().item(s.delete_host, 'T', 2);
        }
        if sessions_of(cx, self.list.sel()).next().is_some() {
            m.item(s.disconnect, 'D', 4);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Notice(Notice::Changed) | Message::Reply(Reply::Done) => self.follow(cx),
            Message::Command(id) => self.command(cx, id),
            Message::Confirmed(i) => {
                delete_host(cx, i as usize);
                Nav::Stay
            }
            _ => Nav::Stay,
        }
    }

    fn save(&self) -> Resume {
        super::parts::save_list(&self.list, self.pending.into(), self.files.into())
    }

    fn restore(&mut self, cx: &mut Cx<'_>, r: &Resume) {
        self.list = super::parts::restore_list(r);
        // The vault was opened for this.
        if r.0[2] != 0 && cx.sys.is_open(Lock::Vault) {
            self.files = r.0[3] != 0;
            self.start(cx);
        }
    }
}

/// What is chosen on the page of a host. Below these: how to log in.
mod choice {
    pub const TELNET: u16 = 98;
    pub const DIRECT: u16 = 99;
    pub const HOST: u16 = 100;
    pub const MORE: u16 = 1000;
}

/// How to reach a host. Argument: 0 for a new one, else one more than its
/// place in the list. Every change is stored as it is made.
#[derive(Default)]
pub struct HostEdit {
    /// None until something was typed.
    at: Option<usize>,
    form: HostForm,
    port: Str<5>,
    edits: [Edit; 5],
}

impl HostEdit {
    fn is_blank(&self) -> bool {
        let f = &self.form;
        f.name.is_empty() && f.address.is_empty() && f.user.is_empty() && f.command.is_empty()
    }

    fn store(&mut self, cx: &mut Cx<'_>) {
        // The usual one stands for whatever is no number of a port.
        self.form.port = self.port.parse().ok().filter(|p| *p != 0).unwrap_or(usual_port(self.form.telnet));
        if self.at.is_none() && self.is_blank() {
            return;
        }
        let new = || (0..).take_while(|i| cx.sys.host_form(*i).is_some()).count();
        let at = self.at.unwrap_or_else(new);
        if cx.sys.set_host(at, &self.form) {
            self.at = Some(at);
            // With another address that is open again.
            self.form.old_is_fine = cx.sys.host_form(at).is_some_and(|f| f.old_is_fine);
        } else {
            cx.toast(cx.s.too_many_hosts);
        }
    }

    /// The keys that the vault has, as far as a list of choices goes.
    fn keys(cx: &Cx<'_>) -> impl Iterator<Item = crate::services::Secret> {
        (0..6).map_while(|i| cx.sys.secret(2, i))
    }

    /// The name of the host that leads to this one.
    fn jump(&self, cx: &Cx<'_>) -> Str<32> {
        let Some(via) = self.form.via else { return cx.s.no_via.into() };
        let i = (0..).map_while(|i| Some((i, cx.sys.host_id(i)?))).find(|h| h.1 == via);
        match i.and_then(|(i, _)| cx.sys.host(i)) {
            Some(h) => text!("{} {}", cx.s.via, h.name),
            None => cx.s.via_gone.into(),
        }
    }

    /// Asks which host leads to this one. Not one that needs another itself. A
    /// menu has eight rows: `from` is the first of the hosts in it.
    fn ask_jump(&self, cx: &mut Cx<'_>, from: u16) {
        let mut m = Menu::new();
        m.choice(cx.s.no_via, choice::DIRECT, self.form.via.is_none());
        let fits =
            |i: &usize| Some(*i) != self.at && cx.sys.host_form(*i).is_some_and(|f| f.via.is_none() && !f.telnet);
        let all = (0..).take_while(|i| cx.sys.host_form(*i).is_some()).filter(fits);
        let mut rest = all.skip(from.into()).filter_map(|i| Some((cx.sys.host_id(i)?, cx.sys.host(i)?.name)));
        for (id, name) in rest.by_ref().take(6) {
            m.choice(&name, choice::HOST + u16::from(id), self.form.via == Some(id));
        }
        if rest.next().is_some() {
            m.choice(cx.s.more_hosts, choice::MORE + from + 6, false);
        }
        cx.choose(m);
    }
}

impl Screen for HostEdit {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.at = (arg as usize).checked_sub(1);
        self.form = self.at.and_then(|i| cx.sys.host_form(i)).unwrap_or(HostForm { port: 22, ..HostForm::default() });
        if self.form.port != usual_port(self.form.telnet) {
            self.port = text!("{}", self.form.port);
        }
        let f = &self.form;
        let texts: [&str; 5] = [&f.name, &f.address, &self.port, &f.user, &f.command];
        self.edits = texts.map(Edit::at_end);
    }

    /// Nothing stays of a host without a word.
    fn leave(&mut self, cx: &mut Cx<'_>) {
        if self.is_blank()
            && let Some(i) = self.at.take()
        {
            delete_host(cx, i);
        }
    }

    /// A new host has a place by now.
    fn save(&self) -> Resume {
        Resume([self.at.map_or(0, |i| i as u32 + 1), 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, cx: &mut Cx<'_>, r: &Resume) {
        self.open(cx, r.0[0]);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(if self.at.is_some() { s.edit_host } else { s.new_host_word });
        let row = |i: i32| Rect::new(74, CONTENT.y + 6 + i * 32, 158, 26);
        let telnet = self.form.telnet;
        // It knows neither a user nor a command: the host asks by itself.
        let of_ssh = |i: usize| matches!(i, 3 | 5);
        for (i, label) in s.host_fields.iter().enumerate().filter(|(i, _)| !(telnet && of_ssh(*i))) {
            ui.c.label(8, row(i as i32).y + 9, 62, label, &SMALL_BOLD, Ink::Black);
        }
        let jump = self.jump(cx);
        let ([name, address, port, user, command], f) = (&mut self.edits, &mut self.form);
        let mut changed = ui.autofocus().field(row(0), name, &mut f.name, "");
        changed |= ui.field(row(1), address, &mut f.address, s.address_hint);
        changed |= ui.number_field(Rect { w: 60, ..row(2) }, port, &mut self.port, if telnet { "23" } else { "22" });
        let jump = ui.wide_popup(145, row(2).y + 9, 87, UI.fit(&jump, 224 - 145).0);
        if !telnet {
            changed |= ui.field(row(3), user, &mut f.user, "");
        }
        let login: Str<48> = match f.key {
            _ if telnet => s.telnet.into(),
            None => s.password.into(),
            Some(id) => cx.sys.secret_by_id(id).map_or(s.key_word.into(), |k| k.title),
        };
        let choose = ui.wide_popup(78, row(4).y + 9, 154, &login);
        if telnet {
            ui.c.prose((8, row(5).y), 224, 13, s.telnet_note, &SMALL, Ink::Black, row(6).y + 30);
        } else {
            changed |= ui.field(row(5), command, &mut f.command, s.command_hint);
            ui.c.prose((8, row(6).y), 224, 13, s.login_note, &SMALL, Ink::Black, row(6).y + 30);
        }
        // Which exchange it was, and whether the next one may be as old.
        let last: Str<48> = match self.at.and_then(|i| cx.sys.host_exchange(i)) {
            Some(x) => text!("{}{}", s.last_exchange[usize::from(x.is_quantum_safe())], x.name()),
            None => s.no_exchange.into(),
        };
        let warns = Row::new(s.warn_of_old).second(&last).toggle(!f.old_is_fine).last();
        if !telnet && ui.row(Rect::new(0, CONTENT.bottom() - ROW, CONTENT.w, ROW), &warns).clicked {
            f.old_is_fine = !f.old_is_fine;
            changed = true;
        }
        if changed {
            self.store(cx);
        }
        if jump {
            self.ask_jump(cx, 0);
        }
        if choose {
            if !cx.sys.is_open(Lock::Vault) {
                // The names of the keys are in there.
                return Nav::Go(Id::Pin, what::VAULT);
            }
            let mut m = Menu::new();
            m.choice(s.password, 0, self.form.key.is_none() && !telnet);
            for (i, k) in Self::keys(cx).enumerate() {
                m.choice(&k.title, i as u16 + 1, self.form.key == Some(k.id));
            }
            m.choice(s.telnet, choice::TELNET, telnet);
            cx.choose(m);
        }
        let mut bar = ui.bar();
        if bar.left(s.done) {
            return Nav::Back;
        }
        if self.at.is_some() && bar.left(Button::only(&icons::TRASH, s.delete)) {
            return self.message(cx, Message::Command(0));
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if self.at.is_some() {
            m.item(cx.s.delete_host, 'T', 0);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match (m, self.at) {
            (Message::Command(_), Some(i)) => ask_to_delete(cx, i),
            (Message::Confirmed(_), Some(i)) => {
                delete_host(cx, i);
                return Nav::Back;
            }
            (Message::Chosen(from @ choice::MORE..), _) => self.ask_jump(cx, from - choice::MORE),
            (Message::Chosen(i @ choice::DIRECT..), _) => {
                self.form.via = i.checked_sub(choice::HOST).map(|id| id as u8);
                self.store(cx);
            }
            (Message::Chosen(choice::TELNET), _) => {
                (self.form.telnet, self.form.key) = (true, None);
                self.store(cx);
            }
            (Message::Chosen(i), _) => {
                self.form.telnet = false;
                self.form.key = (i as usize).checked_sub(1).and_then(|i| Self::keys(cx).nth(i)).map(|k| k.id);
                self.store(cx);
            }
            _ => {}
        }
        Nav::Stay
    }
}

/// `53-host-key`, a sheet: what the host's key is, or what it wants to know.
#[derive(Default)]
pub struct HostAsks {
    /// The question that the answer is for.
    asked: Option<Link>,
    answer: Str<128>,
    edit: Edit,
    /// Not to be asked about again.
    never: bool,
}

impl Drop for HostAsks {
    fn drop(&mut self) {
        self.answer.wipe();
    }
}

impl HostAsks {
    fn draw_key(ui: &mut Ui<'_>, r: Rect, kind: &str, print: &str) {
        let (x, y) = (r.x + 14, r.y + 6);
        ui.c.text(x, y, &text!("{kind} SHA256:") as &Str<40>, &TERM6, Ink::Black);
        let mut rest = print;
        for i in 1..4 {
            let (line, more) = rest.split_at_checked(20).unwrap_or((rest, ""));
            ui.c.text(x, y + 13 * i, line, &TERM6, Ink::Black);
            rest = more;
        }
    }
}

fn asks(l: &Link) -> bool {
    !matches!(l, Link::Open | Link::Connecting | Link::Closed(_))
}

impl Screen for HostAsks {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let link = cx.sys.link();
        if self.asked != Some(link) {
            // What was typed for one question must not answer the next.
            *self = Self::default();
            self.asked = Some(link);
            ui.refocus();
        }
        let name = cx.sys.name();
        let field = |ui: &mut Ui<'_>, me: &mut Self, r: Rect, y: i32, secret: bool| {
            let (field, ui) = (Rect::new(r.x + 12, r.y + y, r.w - 24, 26), ui.autofocus());
            if secret {
                ui.secret_field(field, &mut me.edit, &mut me.answer, "");
            } else {
                ui.field(field, &mut me.edit, &mut me.answer, "");
            }
        };
        let cancel = Button::new(s.cancel);
        let used = match &link {
            Link::NewKey { kind, print } => {
                let body: Str<160> = text!("{}{name}{}", s.new_host_ask[0], s.new_host_ask[1]);
                let d = Dialog { head: s.new_host, body: &body, room: 62, ..Dialog::default() };
                let used = ui.dialog(&d, &[cancel.enter(), Button::new(s.trust)], |ui, r| {
                    Self::draw_key(ui, r, kind, print);
                });
                if used == Some(1) {
                    cx.sys.trust_key();
                }
                used
            }
            // Nothing here goes on by one tap or by Enter: the new key must
            // be read and typed.
            Link::ChangedKey { kind, print } => {
                let body: Str<160> = text!("{name}{}", s.changed_host_why);
                let icon = Some(&icons::ALERT);
                let d = Dialog { head: s.changed_host, body: &body, icon, room: 112, y: Some(24), ..Dialog::default() };
                let used = ui.dialog(&d, &[cancel, Button::new(s.replace)], |ui, r| {
                    Self::draw_key(ui, r, kind, print);
                    ui.c.label(r.x + 14, r.y + 66, 232 - (r.x + 14), s.type_key_end, &SMALL, Ink::Black);
                    field(ui, self, r, 80, false);
                });
                if used == Some(1) && !cx.sys.replace_key(&self.answer) {
                    cx.toast(s.other_key);
                    return Nav::Stay;
                }
                used
            }
            Link::OldExchange => {
                let body: Str<160> = text!("{name}{}", s.old_exchange_why);
                let d = Dialog { head: s.old_exchange, body: &body, room: ROW + 6, ..Dialog::default() };
                let used = ui.dialog(&d, &[cancel.enter(), Button::new(s.connect)], |ui, r| {
                    let row = Row::new(s.old_exchange_fine).check(self.never).last();
                    self.never ^= ui.row(Rect::new(r.x + 4, r.y + 2, r.w - 8, ROW), &row).clicked;
                });
                if used == Some(1) {
                    cx.sys.connect_anyway(self.never);
                }
                used
            }
            Link::Password { again } => {
                let wrong = if *again { s.password_wrong } else { "" };
                let body: Str<96> = text!("{wrong}{} {name}", s.password_for);
                let d = Dialog { head: s.connect, body: &body, room: 30, y: Some(120), ..Dialog::default() };
                let used =
                    ui.dialog(&d, &[cancel, Button::new(s.connect).enter()], |ui, r| field(ui, self, r, -2, true));
                if used == Some(1) {
                    cx.sys.answer_host(&self.answer);
                }
                used
            }
            // In the face of the terminal and in a frame: these are the
            // host's words, not the device's.
            Link::Question { text, shown } => {
                let head: Str<48> = text!("{name} {}", s.host_asks);
                let note = if *shown { s.answer_shown } else { s.answer_hidden };
                let d = Dialog { head: &head, body: s.host_words, room: 100, y: Some(60), ..Dialog::default() };
                let used = ui.dialog(&d, &[cancel, Button::new(s.answer).enter()], |ui, r| {
                    let frame = Rect::new(r.x + 12, r.y, r.w - 24, 48);
                    ui.c.frame(frame, 1, Ink::Black);
                    for (i, line) in TERM6.lines(text, frame.w - 12).take(3).enumerate() {
                        ui.c.text(frame.x + 6, frame.y + 6 + 13 * i as i32, line, &TERM6, Ink::Black);
                    }
                    field(ui, self, r, 54, !*shown);
                    ui.c.label(r.x + 14, r.y + 86, 232 - (r.x + 14), note, &SMALL, Ink::Black);
                });
                if used == Some(1) {
                    cx.sys.answer_host(&self.answer);
                }
                used
            }
            _ => return Nav::Reply(Reply::Done),
        };
        if used == Some(0) || (used.is_none() && ui.key(Key::Backspace)) {
            cx.sys.disconnect();
        } else if used.is_none() {
            return Nav::Stay;
        }
        Nav::Reply(Reply::Done)
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let gone = m == Message::Notice(Notice::Changed) && !asks(&cx.sys.link());
        if gone { Nav::Reply(Reply::Done) } else { Nav::Stay }
    }

    fn turns(&self) -> bool {
        true
    }

    fn is_sheet(&self) -> bool {
        true
    }
}
