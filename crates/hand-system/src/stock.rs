//! The record store, for two who use it in turn: the organiser, and a session
//! with a computer.
//!
//! Both run in the same thread. Each call borrows the store until it returns
//! and never waits meanwhile, so the two cannot meet.

use crate::finish;
use crate::sync::Shared as Common;
use core::ops::{Deref, DerefMut};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::rwlock::RwLock;
use embedded_storage_async::nor_flash::NorFlash;
use hand_pim::record::Kind;
use hand_pim::store::{self, BODY, Class, Env, Error, Listed, Meta, Remains, Store};

/// A `RefCell` that a system may refer to when it is handed to another thread.
/// The firmware does that once, at the start. Interrupts are off only while it
/// notes who borrows.
pub(crate) struct Cell<T>(RwLock<CriticalSectionRawMutex, T>);

impl<T> Cell<T> {
    pub const fn new(value: T) -> Self {
        Self(RwLock::new(value))
    }

    /// # Panics
    /// As a `RefCell`: if it is borrowed already, which would be a mistake
    /// here and not something that comes from outside.
    pub fn borrow_mut(&self) -> impl DerefMut<Target = T> {
        self.0.try_write().unwrap_or_else(|_| panic!("already borrowed"))
    }

    /// The same for reading.
    pub fn borrow(&self) -> impl Deref<Target = T> {
        self.0.try_read().unwrap_or_else(|_| panic!("already borrowed"))
    }
}

/// See the [module's](self) description.
#[allow(clippy::large_enum_variant, reason = "there is one, and nothing to put the other into")]
pub(crate) enum Stock<'m, F> {
    Own(Cell<Store<'m, F>>),
    Shared(&'m Common<'m, F>),
}

/// Methods of the store that is borrowed for them, run to their end.
macro_rules! calls {
    ($($f:ident $(<$l:lifetime>)? ($($a:ident: $t:ty),*) -> $r:ty;)*) => {
        $(pub fn $f $(<$l>)? (&self $(, $a: $t)*) -> $r { finish(self.get().$f($($a),*)) })*
    };
}

impl<'m, F: NorFlash> Stock<'m, F> {
    fn cell(&self) -> &Cell<Store<'m, F>> {
        match self {
            Self::Own(c) => c,
            Self::Shared(r) => &r.store,
        }
    }

    pub fn get(&self) -> impl DerefMut<Target = Store<'m, F>> {
        self.cell().borrow_mut()
    }

    /// For what only looks at the index.
    pub fn look(&self) -> impl Deref<Target = Store<'m, F>> {
        self.cell().borrow()
    }

    /// For what takes the store as an argument. `f` must not come back here.
    pub fn with<T>(&self, f: impl FnOnce(&mut Store<'m, F>) -> T) -> T {
        f(&mut self.get())
    }

    calls! {
        read<'b>(id: u32, buf: &'b mut [u8]) -> Result<(Meta, &'b [u8]), Error>;
        peek<'b>(id: u32, buf: &'b mut [u8; BODY]) -> Result<(Meta, &'b [u8], bool), Error>;
        peek_trash<'b>(id: u32, buf: &'b mut [u8; BODY]) -> Result<(Meta, &'b [u8], bool), Error>;
        meta(id: u32) -> Result<Meta, Error>;
        comes_back_private(id: u32) -> Result<bool, Error>;
        add(class: Class, content: &[u8], env: &mut impl Env) -> Result<u32, Error>;
        put(id: u32, class: Class, content: &[u8], env: &mut impl Env) -> Result<(), Error>;
        replace(id: u32, class: Class, content: &[u8], keep: bool, modified: u32, env: &mut impl Env) -> Result<(), Error>;
        delete(id: u32, env: &mut impl Env) -> Result<(), Error>;
        set_category(id: u32, category: u8, env: &mut impl Env) -> Result<(), Error>;
        trash(id: u32, others: &[u32], env: &mut impl Env) -> Result<(), Error>;
        restore(id: u32, env: &mut impl Env) -> Result<(), Error>;
        empty_trash(before: u32, env: &mut impl Env) -> Result<bool, Error>;
        start_emptying(env: &mut impl Env) -> Result<(), Error>;
        empty_on(env: &mut impl Env) -> Result<bool, Error>;
        stop_emptying(env: &mut impl Env) -> Result<(), Error>;
        wipe_some() -> Result<bool, Error>;
        tidy() -> Result<bool, Error>;
        unlock(key: &[u8; 32], env: &mut impl Env) -> Result<(), Error>;
        set_category_name_of(kind: Kind, category: u8, name: &str, env: &mut impl Env) -> Result<(), Error>;
        category_name_of<'b>(kind: Kind, category: u8, buf: &'b mut [u8; BODY]) -> Result<&'b str, Error>;
    }

    /// A session with a computer runs.
    pub fn is_visited(&self) -> bool {
        matches!(self, Self::Shared(s) if s.is_busy())
    }

    /// The owner typed into what a computer has just changed.
    pub fn say_kept(&self) {
        if let Self::Shared(s) = self {
            s.say_kept();
        }
    }

    pub fn is_emptying(&self) -> bool {
        self.look().is_emptying()
    }
    pub fn remains(&self) -> Remains {
        self.look().remains()
    }
    pub fn is_locked(&self) -> bool {
        self.look().is_locked()
    }
    pub fn nth(&self, n: usize) -> Option<Listed> {
        self.look().nth(n)
    }
    pub fn epoch(&self) -> u32 {
        self.look().epoch()
    }
    pub fn epoch_of(&self, kind: Kind) -> u32 {
        self.look().epoch_of(kind)
    }
    pub fn epoch_of_trash(&self) -> u32 {
        self.look().epoch_of_trash()
    }
    pub fn fits(&self, needed: store::Room) -> Result<(), Error> {
        self.look().fits(needed)
    }
    /// Kilobytes left and in all.
    pub fn space(&self) -> (u32, u32) {
        let u = self.look().usage();
        ((u.limit.saturating_sub(u.live) / 1000) as u32, (u.limit / 1000) as u32)
    }
}
