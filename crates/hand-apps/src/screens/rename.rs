//! `29b`: a sheet with one field, for the name of anything.

use super::Id;
use crate::screen::{Cx, Nav, Reply, Screen};
use crate::services::{CATEGORIES, FarKind, FarRow, NameFault, Pin, PlaceFault, Record};
use hand_ui::{Button, Dialog, Edit, Key, Rect, Str, Ui};

/// For something that is not there yet.
pub const NEW: u8 = u8::MAX;

/// What gets a name.
#[derive(Clone, Copy)]
pub enum What {
    /// Its number, or [`NEW`].
    Category(Record, u8),
    /// A file or folder: its row.
    File(usize),
    /// A new folder in the one that is open.
    Folder,
    /// A place of the owner, or [`NEW_PLACE`]: the middle of the map.
    Place(usize),
    /// A file or folder on a host, by its id.
    HostFile(u32),
    HostFolder,
}

/// What the argument begins with for the others than categories.
const FILE: u32 = 1 << 24;
const FOLDER: u32 = 2 << 24;
const PLACE: u32 = 3 << 24;
const HOST_FILE: u32 = 4 << 24;
const HOST_FOLDER: u32 = 5 << 24;
pub const NEW_PLACE: usize = 0xff_ffff;

impl What {
    const KINDS: [Record; 4] = [Record::Event, Record::Contact, Record::Task, Record::Note];

    /// Opens the sheet; [`Reply::Done`] says that the name is stored.
    pub fn ask(self) -> Nav {
        let arg = match self {
            Self::Category(what, i) => (what as u32) << 8 | u32::from(i),
            Self::File(i) => FILE | i as u32,
            Self::Folder => FOLDER,
            Self::Place(i) => PLACE | i as u32,
            Self::HostFile(id) => HOST_FILE | id,
            Self::HostFolder => HOST_FOLDER,
        };
        Nav::Go(Id::Rename, arg)
    }

    fn from(arg: u32) -> Self {
        match arg {
            HOST_FOLDER.. => Self::HostFolder,
            HOST_FILE.. => Self::HostFile(arg - HOST_FILE),
            PLACE.. => Self::Place((arg - PLACE) as usize),
            FOLDER.. => Self::Folder,
            FILE.. => Self::File((arg - FILE) as usize),
            _ => Self::Category(*Self::KINDS.get(arg as usize >> 8).unwrap_or(&Record::Event), arg as u8),
        }
    }

    fn head(self, cx: &Cx<'_>) -> &'static str {
        match self {
            Self::Category(_, NEW) => cx.s.new_category,
            Self::Folder | Self::HostFolder => cx.s.new_folder,
            Self::Place(NEW_PLACE) => cx.s.new_place,
            Self::Category(..) | Self::File(_) | Self::HostFile(_) | Self::Place(_) => cx.s.rename_head,
        }
    }

    fn name(self, cx: &Cx<'_>) -> Str<64> {
        match self {
            Self::Category(what, i) => cx.sys.category(what, i.into()).unwrap_or_default().as_str().into(),
            Self::File(i) => cx.sys.file(i).map(|f| f.name).unwrap_or_default(),
            Self::Folder | Self::HostFolder => Str::new(),
            Self::HostFile(id) => host_row(cx, id).map_or(Str::new(), |f| f.name),
            Self::Place(i) => cx.sys.my_place(i).map_or(Str::new(), |p| p.name.as_str().into()),
        }
    }

    /// Stores it, or says why not. `was` is the name of before.
    fn store(self, cx: &mut Cx<'_>, was: &str, name: &str) -> Result<(), &'static str> {
        match self {
            Self::Category(what, i) => {
                let same =
                    |a: &str| a.chars().flat_map(char::to_lowercase).eq(name.chars().flat_map(char::to_lowercase));
                let other = |k: &usize| *k != usize::from(i) && cx.sys.category(what, *k).is_some_and(|n| same(&n));
                if (0..CATEGORIES).any(|k| other(&k)) {
                    return Err(cx.s.name_taken);
                }
                let name: Str<24> = name.into();
                let done = match i {
                    NEW => cx.sys.make_category(what, &name).is_some(),
                    i => cx.sys.name_category(what, i, &name),
                };
                if done { Ok(()) } else { Err(cx.s.not_stored) }
            }
            Self::Place(i) => {
                let old = cx.sys.my_place(i).filter(|_| i != NEW_PLACE);
                let at = old.map_or(cx.sys.map_place().0, |p| p.at);
                cx.sys.keep_place(old.map(|_| i), &Pin { at, name: name.into() }).map_err(|e| match e {
                    PlaceFault::NoCard => cx.s.no_card,
                    PlaceFault::Full => cx.s.places_full,
                    PlaceFault::Busy => cx.s.card_busy,
                    PlaceFault::Foreign => cx.s.places_foreign,
                })
            }
            Self::HostFile(_) | Self::HostFolder => {
                let done = match self {
                    Self::HostFile(id) => cx.sys.rename_host_file(id, name),
                    _ => cx.sys.make_host_folder(name),
                };
                done.map_err(|e| match e {
                    NameFault::Taken => cx.s.name_taken,
                    NameFault::Bad => cx.s.far_bad_name,
                    NameFault::Busy => cx.s.far_busy,
                })
            }
            Self::File(_) | Self::Folder => {
                let done = match self {
                    // The list may have been read again since.
                    Self::File(i) => (i..cx.sys.files())
                        .chain(0..i)
                        .find(|k| cx.sys.file(*k).is_some_and(|f| f.name == *was))
                        .map_or(Err(NameFault::Busy), |k| cx.sys.rename_file(k, name)),
                    _ => cx.sys.make_folder(name),
                };
                done.map_err(|e| match e {
                    NameFault::Taken => cx.s.name_taken,
                    NameFault::Bad => cx.s.bad_name,
                    NameFault::Busy => cx.s.card_busy,
                })
            }
        }
    }
}

/// The row with this id, if it is still there.
pub fn host_row(cx: &Cx<'_>, id: u32) -> Option<FarRow> {
    cx.sys.host_file((id & 0xffff) as usize).filter(|f| f.id == id)
}

/// Argument: from [`What::ask`].
pub struct Rename {
    what: What,
    was: Str<64>,
    name: Str<64>,
    edit: Edit,
}

impl Default for Rename {
    fn default() -> Self {
        Self { what: What::Category(Record::Event, NEW), was: Str::new(), name: Str::new(), edit: Edit::default() }
    }
}

impl Screen for Rename {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.what = What::from(arg);
        self.name = self.what.name(cx);
        self.was = self.name;
        // Before the ending of a file, which mostly stays.
        let is_file = match self.what {
            What::File(i) => cx.sys.file(i).is_some_and(|f| !f.folder),
            What::HostFile(id) => host_row(cx, id).is_some_and(|f| f.kind == FarKind::File),
            _ => false,
        };
        let end = self.name.rfind('.').filter(|n| is_file && *n > 0).unwrap_or(self.name.len());
        self.edit = Edit::at(end);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let done = Button::new(s.done).enter();
        let done = if self.name.trim().is_empty() { done.disabled(s.no_name) } else { done };
        let d = Dialog { head: self.what.head(cx), room: 30, ..Dialog::default() };
        let used = ui.dialog(&d, &[Button::new(s.cancel), done], |ui, r| {
            let field = Rect::new(r.x + 12, r.y - 2, r.w - 24, 26);
            ui.autofocus().field(field, &mut self.edit, &mut self.name, s.name);
        });
        match used {
            Some(1) => {
                let name = self.name;
                match self.what.store(cx, &self.was, name.trim()) {
                    Ok(()) => return Nav::Reply(Reply::Done),
                    Err(why) => cx.toast(why),
                }
                Nav::Stay
            }
            Some(_) => Nav::Back,
            None if ui.key(Key::Backspace) => Nav::Back,
            None => Nav::Stay,
        }
    }

    fn is_sheet(&self) -> bool {
        true
    }
}
