//! The functions that `site/install/install.js` calls.
//!
//! Plain numbers go in and out, and the module imports nothing: there is no generated code between the two, and nothing
//! to keep in step with a tool of another version. Bytes go through memory that this side owns: the page asks for
//! room, fills it, and says what it is.
//!
//! One session, as there is one page.
use std::cell::RefCell;

use crate::io::{Answer, Ask, Step};
use crate::report;
use crate::rules::Model;
use crate::session::{Choice, Session, Task, Way};
use crate::signed::KEYS;
use crate::stop::{Stop, Yes};

struct Page {
    session: Session,
    /// What the page has brought: a file, or what came over the port.
    room: Vec<u8>,
    /// What is for the page: JSON, or bytes for the port.
    out: Vec<u8>,
}

thread_local! {
    static PAGE: RefCell<Page> =
        RefCell::new(Page { session: Session::new(KEYS), room: Vec::new(), out: Vec::new() });
}

fn with<T>(f: impl FnOnce(&mut Page) -> T) -> T {
    PAGE.with(|p| f(&mut p.borrow_mut()))
}

impl Page {
    /// 1 for yes, 0 for no; why is in the output.
    fn say(&mut self, r: Result<String, Stop>) -> u32 {
        let good = r.is_ok();
        self.out = r.unwrap_or_else(report::stop).into_bytes();
        good.into()
    }
}

/// Room for `len` bytes from the page. It is good until the next call of any function here.
#[unsafe(no_mangle)]
pub extern "C" fn hi_room(len: usize) -> *mut u8 {
    with(|p| {
        p.room = vec![0; len];
        p.room.as_mut_ptr()
    })
}

/// Where the output of the last call is, and how long.
#[unsafe(no_mangle)]
pub extern "C" fn hi_out() -> *const u8 {
    with(|p| p.out.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn hi_out_len() -> usize {
    with(|p| p.out.len())
}

/// Whether this page has a key to check a release with.
#[unsafe(no_mangle)]
pub extern "C" fn hi_has_key() -> u32 {
    (!KEYS.is_empty()).into()
}

/// What is in the room is: 0 the release, 1 a firmware of the visitor's own, 2 the boot loader, 3 a copy to bring back,
/// 4 a copy of this device from before, 5 the copy as it was saved, to compare.
#[unsafe(no_mangle)]
pub extern "C" fn hi_file(what: u32) -> u32 {
    with(|p| {
        let file = std::mem::take(&mut p.room);
        let s = &mut p.session;
        let nothing = |()| String::from("{}");
        let r = match what {
            0 => s.set_release(file).and_then(|()| s.release().map(report::release).ok_or(Stop::Order)),
            1 => s.set_own(file).map(nothing),
            2 => s.set_loader(file).map(nothing),
            3 => s.set_file(file).map(|f| report::from(f).into()),
            4 => s.set_copy(file).map(nothing),
            5 => s.check_saved(&file).map(nothing),
            _ => Err(Stop::Order),
        };
        p.say(r)
    })
}

/// Where the copy is, once it is whole; its length is [`hi_copy_len`].
#[unsafe(no_mangle)]
pub extern "C" fn hi_copy() -> *const u8 {
    with(|p| p.session.copy().map_or(std::ptr::null(), <[u8]>::as_ptr))
}

#[unsafe(no_mangle)]
pub extern "C" fn hi_copy_len() -> usize {
    with(|p| p.session.copy().map_or(0, <[u8]>::len))
}

/// Begins a task: 0 look, 1 save, 2 first installation, 3 update, 4 second part, 5 bring back, 6 leave. For a copy, 16
/// random bytes are in the room.
#[unsafe(no_mangle)]
pub extern "C" fn hi_begin(way: u32, task: u32, model: u32, yes: u32) -> u32 {
    with(|p| {
        let yes = Yes(yes);
        let choice = Choice { own: yes.has(Yes::OWN), model: Model::from_number(model), yes };
        let way = match way {
            0 => Way::Lines,
            1 => Way::Hand,
            _ => Way::Same,
        };
        let task = match task {
            0 => Ok(Task::Look),
            1 => std::mem::take(&mut p.room).try_into().map(|salt| Task::Save { salt }).map_err(|_| Stop::Order),
            2 => Ok(Task::First(choice)),
            3 => Ok(Task::Update(choice)),
            4 => Ok(Task::Second),
            5 => Ok(Task::BringBack { yes }),
            6 => Ok(Task::Leave),
            _ => Err(Stop::Order),
        };
        let r = task.and_then(|t| p.session.begin(way, t)).map(|()| "{}".into());
        p.say(r)
    })
}

/// The next thing to do with the port. `answer`: 0 none yet, 1 done, 2 what was read is in the room, 3 the port is gone.
///
/// Gives 0 done, the result is in the output; 1 write the output; 2 read; 3 set the lines; 4 wait. In the upper bits,
/// from the fourth on: the milliseconds, or bit 0 for DTR and bit 1 for RTS.
#[unsafe(no_mangle)]
pub extern "C" fn hi_step(answer: u32, now: f64) -> u32 {
    with(|p| {
        let answer = match answer {
            0 => None,
            1 => Some(Answer::Done),
            2 => Some(Answer::Bytes(std::mem::take(&mut p.room))),
            _ => Some(Answer::Lost),
        };
        match p.session.step(answer, now) {
            Step::Done(r) => {
                p.out = report::outcome(&r).into_bytes();
                0
            }
            Step::Ask(Ask::Write(b)) => {
                p.out = b;
                1
            }
            Step::Ask(Ask::Read { ms }) => 2 | ms << 4,
            Step::Ask(Ask::Lines { dtr, rts }) => 3 | u32::from(dtr) << 4 | u32::from(rts) << 5,
            Step::Ask(Ask::Sleep { ms }) => 4 | ms << 4,
        }
    })
}

/// How far the task is, as JSON in the output.
#[unsafe(no_mangle)]
pub extern "C" fn hi_progress(now: f64) {
    with(|p| p.out = report::progress(&p.session.progress(), now).into_bytes());
}

/// A simulated chip for the tests of the page. The published module does not have it.
#[cfg(feature = "sim")]
mod sim {
    use super::{Answer, Ask, RefCell, with};
    use crate::sim::{Sim, starts};

    thread_local! {
        static SIM: RefCell<Option<Sim>> = const { RefCell::new(None) };
    }

    fn sim<T>(f: impl FnOnce(&mut Sim) -> T) -> T {
        SIM.with(|s| f(s.borrow_mut().as_mut().expect("no chip yet")))
    }

    /// The room is its flash.
    #[unsafe(no_mangle)]
    pub extern "C" fn sim_new() {
        let flash = with(|p| std::mem::take(&mut p.room));
        SIM.with(|s| *s.borrow_mut() = Some(Sim::new(flash)));
    }

    /// The room goes to the chip. 0 if the cable is out.
    #[unsafe(no_mangle)]
    pub extern "C" fn sim_write() -> u32 {
        let data = with(|p| std::mem::take(&mut p.room));
        sim(|s| u32::from(s.answer(&Ask::Write(data)) != Answer::Lost))
    }

    /// What has come is the output. 0 if the cable is out.
    #[unsafe(no_mangle)]
    pub extern "C" fn sim_read() -> u32 {
        match sim(|s| s.answer(&Ask::Read { ms: 0 })) {
            Answer::Bytes(b) => with(|p| {
                p.out = b;
                1
            }),
            _ => 0,
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn sim_lines(dtr: u32, rts: u32) -> u32 {
        sim(|s| u32::from(s.answer(&Ask::Lines { dtr: dtr != 0, rts: rts != 0 }) != Answer::Lost))
    }

    /// Pulls the cable after so many more changes of the flash; 0 puts it in again.
    #[unsafe(no_mangle)]
    pub extern "C" fn sim_cut(after: u32) {
        sim(|s| match after {
            0 => s.plug_in(),
            n => s.faults.cut_after_changes = Some(s.changes + u64::from(n)),
        });
    }

    /// The flash is the output.
    #[unsafe(no_mangle)]
    pub extern "C" fn sim_flash() {
        let flash = sim(|s| s.flash.clone());
        with(|p| p.out = flash);
    }

    /// Where the firmware begins that would start, or 0.
    #[unsafe(no_mangle)]
    pub extern "C" fn sim_starts() -> usize {
        sim(|s| starts(&s.flash).unwrap_or(0))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn sim_is_in_loader() -> u32 {
        sim(|s| s.is_in_loader().into())
    }
}
