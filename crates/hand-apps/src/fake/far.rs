//! The files of a host that is not there.

use super::Fake;
use crate::services::{Console as _, FarFiles, FarKind, FarNews, FarRow, Ferry, Files as _, Link, NameFault};
use hand_ui::{Str, text};

#[derive(Clone, Copy)]
struct Thing {
    /// The folder that it lies in.
    above: &'static str,
    name: Str<64>,
    kind: FarKind,
    bytes: u64,
}

const THINGS: [(&str, &str, FarKind, u64); 11] = [
    ("/", "home", FarKind::Folder, 0),
    ("/home", "pi", FarKind::Folder, 0),
    ("/home/pi", "logs", FarKind::Folder, 0),
    ("/home/pi", "maps", FarKind::Folder, 0),
    ("/home/pi", "site", FarKind::Folder, 0),
    ("/home/pi", "backup.tar", FarKind::File, 48_300_000),
    ("/home/pi", "latest.log", FarKind::Link, 0),
    ("/home/pi", "north-coast.hmap", FarKind::File, 21_400_000),
    ("/home/pi", "notes.txt", FarKind::File, 1812),
    ("/home/pi/logs", "mesh.log", FarKind::File, 18_231),
    ("/home/pi/logs", "wx.csv", FarKind::File, 9042),
];

/// See the module's description.
pub struct Far {
    pub for_files: bool,
    path: Str<96>,
    things: [Option<Thing>; 16],
    opened: u32,
    pub ferry: Option<Ferry>,
    pub news: Option<FarNews>,
}

impl Far {
    pub(super) fn new() -> Self {
        let mut things = [None; 16];
        for (to, (above, name, kind, bytes)) in things.iter_mut().zip(THINGS) {
            *to = Some(Thing { above, name: name.into(), kind, bytes });
        }
        Self { for_files: false, path: Str::new(), things, opened: 0, ferry: None, news: None }
    }

    pub(super) fn is_shell(&mut self) {
        self.for_files = false;
    }

    fn at(&self, i: usize) -> Option<usize> {
        let here = |t: &Option<Thing>| t.is_some_and(|t| *t.above == *self.path);
        self.things.iter().enumerate().filter(|t| here(t.1)).nth(i).map(|t| t.0)
    }

    fn check(&self, name: &str) -> Result<(), NameFault> {
        if name.trim().is_empty() || name.contains(['/', '\\']) {
            return Err(NameFault::Bad);
        }
        let taken = self.things.iter().flatten().any(|t| *t.above == *self.path && t.name == *name);
        if taken { Err(NameFault::Taken) } else { Ok(()) }
    }

    fn go(&mut self, to: &str) {
        (self.path, self.opened) = (to.into(), self.opened + 1);
    }

    /// The file on its way has arrived.
    pub fn arrive(&mut self) {
        if let Some(f) = self.ferry.take() {
            self.news = Some(FarNews::Said(text!("In Downloads: {}", f.name)));
        }
    }
}

impl FarFiles for Fake {
    fn open_host_files(&mut self, i: usize) -> bool {
        if !self.connect(i) {
            return false;
        }
        self.far = Far::new();
        self.far.for_files = true;
        self.far.go("/home/pi");
        true
    }
    fn is_for_files(&self) -> bool {
        self.far.for_files
    }
    fn host_folder(&self) -> Str<96> {
        self.far.path
    }
    fn host_folder_opened(&self) -> (u32, usize) {
        (self.far.opened, 0)
    }
    fn host_is_busy(&self) -> bool {
        self.far.ferry.is_some()
    }
    fn host_files(&self) -> usize {
        (0..).take_while(|i| self.far.at(*i).is_some()).count()
    }
    fn more_host_files(&self) -> bool {
        false
    }
    fn host_file(&self, i: usize) -> Option<FarRow> {
        let t = self.far.things[self.far.at(i)?]?;
        Some(FarRow { name: t.name, kind: t.kind, bytes: t.bytes, id: i as u32 })
    }
    fn open_host_file(&mut self, id: u32) -> bool {
        let Some(f) = self.host_file(id as usize).filter(|_| self.link == Link::Open && self.far.ferry.is_none())
        else {
            return false;
        };
        if f.kind == FarKind::Folder {
            let above = if self.far.path == "/" { "" } else { &*self.far.path };
            let to: Str<96> = text!("{above}/{}", f.name);
            self.far.go(&to);
        } else {
            self.far.ferry = Some(Ferry { name: f.name.as_str().into(), up: false, done: 0, all: f.bytes });
        }
        true
    }
    fn leave_host_folder(&mut self) -> bool {
        let path = self.far.path;
        let Some((above, _)) = path.rsplit_once('/').filter(|p| !p.1.is_empty() && self.far.ferry.is_none()) else {
            return false;
        };
        self.far.go(if above.is_empty() { "/" } else { above });
        true
    }
    fn make_host_folder(&mut self, name: &str) -> Result<(), NameFault> {
        self.far.check(name)?;
        let above = THINGS.iter().map(|t| t.0).find(|a| self.far.path == **a).ok_or(NameFault::Busy)?;
        let to = self.far.things.iter_mut().find(|t| t.is_none()).ok_or(NameFault::Busy)?;
        *to = Some(Thing { above, name: name.into(), kind: FarKind::Folder, bytes: 0 });
        Ok(())
    }
    fn rename_host_file(&mut self, id: u32, name: &str) -> Result<(), NameFault> {
        self.far.check(name)?;
        let at = self.far.at(id as usize).ok_or(NameFault::Busy)?;
        if let Some(t) = &mut self.far.things[at] {
            t.name = name.into();
        }
        Ok(())
    }
    fn delete_host_file(&mut self, id: u32) -> bool {
        self.far.at(id as usize).is_some_and(|at| self.far.things[at].take().is_some())
    }
    fn send_to_host(&mut self, replace: bool) -> bool {
        let Some(c) = self.carried() else { return false };
        if !replace && self.far.check(&c.name).is_err() {
            self.far.news = Some(FarNews::Exists(c.name));
        } else {
            self.far.ferry = Some(Ferry { name: c.name, up: true, done: 0, all: 1000 });
        }
        true
    }
    fn ferry(&self) -> Option<Ferry> {
        self.far.ferry
    }
    fn stop_ferry(&mut self) {
        self.far.ferry = None;
    }
    fn host_news(&mut self) -> Option<FarNews> {
        self.far.news.take()
    }
}
