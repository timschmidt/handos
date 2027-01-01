//! What the page can ask for, one task after the other, and what is kept in between: the files, the copy, the device.
use std::rc::Rc;

use hand_update::PublicKey;

use crate::backup::{self, From};
use crate::chip::Chip;
use crate::io::{Answer, Ask, Io, Progress, Running, Stage, Step};
use crate::look::{Found, Look};
use crate::map::{BLOCK, FLASH, STORES};
use crate::rom::{Mac, Rom};
use crate::rules::{self, Copy, Firmware, Model, Plan};
use crate::signed::Release;
use crate::stop::{Stop, Yes};

/// How to come to the chip's loader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Restart the chip into it, over the two lines of the port.
    Lines,
    /// Somebody did that with the key BOOT.
    Hand,
    /// It is there since the task before.
    Same,
}

/// What to install, and what the visitor said to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    /// The visitor's own file and not the release.
    pub own: bool,
    pub model: Model,
    pub yes: Yes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    /// Which device is this, and what is on it?
    Look,
    /// Copy the whole flash. Goes on where it was cut off. The salt has to be random.
    Save {
        salt: [u8; 16],
    },
    First(Choice),
    Update(Choice),
    /// The Rune image of the release whose firmware has passed its trial.
    Second,
    BringBack {
        yes: Yes,
    },
    /// Restart the device from its flash.
    Leave,
}

/// What a task has found or done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub look: Option<Look>,
    /// The second part of the release belongs onto this device and is not there.
    pub second: bool,
}

/// A copy, perhaps not whole yet.
struct Kept {
    mac: Mac,
    /// 16 MB, and the last sector once it is whole.
    data: Vec<u8>,
    /// Which blocks are in it.
    have: Vec<bool>,
    /// The visitor brought it as a file; it was not read just now.
    is_file: bool,
    /// The file that the visitor stored was chosen and read again, and is the same.
    is_stored: bool,
}

impl Kept {
    fn is_whole(&self) -> bool {
        self.data.len() == backup::FILE
    }
}

#[derive(Default)]
struct State {
    keys: Vec<PublicKey>,
    release: Option<Rc<Release>>,
    own: Vec<u8>,
    loader: Vec<u8>,
    /// The file to bring back.
    file: Vec<u8>,
    device: Option<Mac>,
    by_hand: bool,
    copy: Option<Kept>,
    /// A first installation has begun on this device and did not end.
    begun: Option<Mac>,
}

type Outcome = Result<Report, Stop>;

pub struct Session {
    io: Io,
    /// Away while a task runs.
    state: Option<State>,
    running: Option<Running<(State, Outcome)>>,
}

impl Session {
    /// Takes releases that are signed with one of `keys`.
    #[must_use]
    pub fn new(keys: &[PublicKey]) -> Self {
        let state = State { keys: keys.to_vec(), ..State::default() };
        Self { io: Io::default(), state: Some(state), running: None }
    }

    fn idle(&mut self) -> Result<&mut State, Stop> {
        self.state.as_mut().ok_or(Stop::Order)
    }

    /// The release: a signed file.
    pub fn set_release(&mut self, file: Vec<u8>) -> Result<(), Stop> {
        let s = self.idle()?;
        s.release = None;
        if s.keys.is_empty() {
            return Err(Stop::NoRelease);
        }
        let r = Release::open(file, &s.keys)?;
        rules::check_release(&r)?;
        s.release = Some(Rc::new(r));
        Ok(())
    }

    #[must_use]
    pub fn release(&self) -> Option<&Release> {
        self.state.as_ref()?.release.as_deref()
    }

    /// A firmware of the visitor's own. Says at once whether it could be installed at all.
    pub fn set_own(&mut self, file: Vec<u8>) -> Result<(), Stop> {
        let s = self.idle()?;
        s.own = Vec::new();
        rules::check_firmware(&file, false)?;
        s.own = file;
        Ok(())
    }

    /// The boot loader for a first installation.
    pub fn set_loader(&mut self, file: Vec<u8>) -> Result<(), Stop> {
        self.idle()?.loader = file;
        Ok(())
    }

    /// The copy as a file, once it is whole.
    #[must_use]
    pub fn copy(&self) -> Option<&[u8]> {
        self.state.as_ref()?.copy.as_ref().filter(|c| c.is_whole()).map(|c| &c.data[..])
    }

    /// The visitor chose a copy to bring back. After the first look at the device.
    pub fn set_file(&mut self, file: Vec<u8>) -> Result<From, Stop> {
        let s = self.idle()?;
        s.file = Vec::new();
        let from = backup::open(&file, s.device.ok_or(Stop::Order)?)?;
        s.file = file;
        Ok(from)
    }

    /// The visitor has a copy of this very device from before, and wants no new one. Whether that will do, the
    /// installation decides.
    pub fn set_copy(&mut self, file: Vec<u8>) -> Result<(), Stop> {
        let s = self.idle()?;
        let mac = s.device.ok_or(Stop::Order)?;
        if backup::open(&file, mac)? != From::ThisDevice {
            return Err(Stop::OtherDevice);
        }
        let have = vec![true; (FLASH / BLOCK) as usize];
        s.copy = Some(Kept { mac, data: file, have, is_file: true, is_stored: true });
        Ok(())
    }

    /// Whether this file, as it was saved, is the copy that is held here. A first installation waits for it: a browser
    /// says nothing of a file that it could not store.
    pub fn check_saved(&mut self, file: &[u8]) -> Result<(), Stop> {
        let copy = self.idle()?.copy.as_mut().filter(|c| c.is_whole()).ok_or(Stop::NoBackup)?;
        if copy.data != file {
            return Err(Stop::BackupDamaged);
        }
        copy.is_stored = true;
        Ok(())
    }

    pub fn begin(&mut self, way: Way, task: Task) -> Result<(), Stop> {
        let mut state = self.state.take().ok_or(Stop::Order)?;
        let io = self.io.clone();
        self.running = Some(Running::new(io.clone(), async move {
            let out = run(io, &mut state, way, task).await;
            (state, out)
        }));
        Ok(())
    }

    /// The next thing to do with the port. `answer` is what came of the one before; `now` are milliseconds.
    ///
    /// After [`Answer::Lost`] a task ends soon. It must be led to its end: it has the files.
    pub fn step(&mut self, answer: Option<Answer>, now: f64) -> Step<Outcome> {
        let Some(running) = &mut self.running else { return Step::Done(Err(Stop::Order)) };
        match running.step(answer, now) {
            Step::Ask(a) => Step::Ask(a),
            Step::Done((state, out)) => {
                self.state = Some(state);
                self.running = None;
                Step::Done(out)
            }
        }
    }

    #[must_use]
    pub fn progress(&self) -> Progress {
        self.io.progress()
    }

    /// Runs a task to its end on a port that answers at once.
    pub fn run(&mut self, way: Way, task: Task, mut port: impl FnMut(&Ask) -> (Answer, f64)) -> Outcome {
        self.begin(way, task)?;
        let (mut answer, mut now) = (None, 0.0);
        loop {
            match self.step(answer.take(), now) {
                Step::Done(out) => return out,
                Step::Ask(ask) => {
                    let (a, t) = port(&ask);
                    (answer, now) = (Some(a), t);
                }
            }
        }
    }
}

async fn connect(io: Io, state: &mut State, way: Way) -> Result<Chip, Stop> {
    io.begin(Stage::Connect, 0);
    let mut rom = Rom::new(io);
    match way {
        Way::Lines => {
            // Before: the port may vanish with the restart, and the page then goes on with `Way::Same`.
            state.by_hand = false;
            rom.enter().await?;
        }
        Way::Hand => state.by_hand = true,
        Way::Same => {}
    }
    rom.sync().await?;
    rom.check_chip().await?;
    rom.calm_watchdogs().await?;
    let mac = rom.mac().await?;
    if rom.flash_size().await? != FLASH {
        return Err(Stop::FlashSize);
    }
    Ok(Chip { rom, mac })
}

async fn run(io: Io, state: &mut State, way: Way, task: Task) -> Outcome {
    if task == Task::Leave {
        let mut rom = Rom::new(io);
        if state.by_hand {
            rom.sync().await?;
            rom.restart_by_watchdog().await?;
        } else {
            rom.restart().await?;
        }
        return Ok(Report::default());
    }
    let mut chip = connect(io.clone(), state, way).await?;
    if task == Task::Look {
        state.device = Some(chip.mac);
    } else if state.device.ok_or(Stop::Order)? != chip.mac {
        return Err(Stop::OtherDevice);
    }
    if let Task::Save { salt } = task {
        save(&mut chip, state, salt).await?;
        return Ok(Report::default());
    }
    if let Task::BringBack { yes } = task {
        let from = backup::open(&state.file, chip.mac)?;
        let plan = rules::bring_back(&state.file, from, yes)?;
        chip.write(&plan.pieces, &plan.switch).await?;
        state.begun = None;
        return Ok(Report::default());
    }
    // Always anew, not what an earlier look has said: the device may have run since.
    io.begin(Stage::Look, 0);
    let look = chip.look().await?;
    let plan = match task {
        Task::First(c) => {
            let copy = judge(&mut chip, state, &look).await?;
            let plan = rules::first(copy, &state.loader, &firmware(state, c)?, c.model, c.yes)?;
            state.begun = Some(chip.mac);
            plan
        }
        Task::Update(c) => rules::update(&look, &firmware(state, c)?, c.model, c.yes)?,
        Task::Second => second(&mut chip, state, &look).await?.ok_or(Stop::NoSecond)?,
        _ => {
            let second = second(&mut chip, state, &look).await?.is_some();
            return Ok(Report { look: Some(look), second });
        }
    };
    chip.write(&plan.pieces, &plan.switch).await?;
    if matches!(task, Task::First(_)) {
        state.begun = None;
    }
    let look = chip.look().await?;
    Ok(Report { look: Some(look), second: false })
}

fn firmware(state: &State, choice: Choice) -> Result<Firmware<'_>, Stop> {
    if choice.own {
        return if state.own.is_empty() { Err(Stop::Format) } else { Ok(Firmware::Own(&state.own)) };
    }
    state.release.as_deref().map(Firmware::Release).ok_or(Stop::NoRelease)
}

/// What is to be done about the second part, if it belongs here and is not there.
async fn second(chip: &mut Chip, state: &State, look: &Look) -> Result<Option<Plan>, Stop> {
    let Some(release) = &state.release else { return Ok(None) };
    let Ok(plan) = rules::second(look, release) else { return Ok(None) };
    let Some(rune) = &release.rune else { return Ok(None) };
    // Its record is written last, so it speaks for the image too.
    let is_there = chip.holds(rune.placed.0, &rune.placed.1).await?;
    Ok((!is_there).then_some(plan))
}

/// Reads the whole flash into the copy. Blocks from an earlier try stay if they are still the same.
async fn save(chip: &mut Chip, state: &mut State, salt: [u8; 16]) -> Result<(), Stop> {
    let blocks = (FLASH / BLOCK) as usize;
    let old = state.copy.take().filter(|c| c.mac == chip.mac && !c.is_file);
    let copy = state.copy.insert(old.unwrap_or_else(|| Kept {
        mac: chip.mac,
        data: Vec::with_capacity(backup::FILE),
        have: vec![false; blocks],
        is_file: false,
        is_stored: false,
    }));
    copy.is_stored = false;
    copy.data.resize(FLASH as usize, 0xFF);
    let io = chip.rom.io().clone();
    let block = BLOCK as usize;
    // The device may have run since. All blocks of a copy have to be from one time.
    io.begin(Stage::Compare, copy.have.iter().filter(|h| **h).count() as u64 * u64::from(BLOCK));
    for (i, have) in copy.have.iter_mut().enumerate().filter(|(_, h)| **h) {
        *have = chip.holds((i * block) as u32, &copy.data[i * block..][..block]).await?;
        io.more(u64::from(BLOCK));
    }
    io.begin(Stage::Read, copy.have.iter().filter(|h| !**h).count() as u64 * u64::from(BLOCK));
    for (i, have) in copy.have.iter_mut().enumerate().filter(|(_, h)| !**h) {
        chip.read_block((i * block) as u32, &mut copy.data[i * block..][..block]).await?;
        *have = true;
    }
    backup::seal(&mut copy.data, salt, chip.mac);
    Ok(())
}

/// Whether the copy will do for a first installation: it holds what is on the device now, or what was there when the
/// installation began.
async fn judge(chip: &mut Chip, state: &State, look: &Look) -> Result<Option<Copy>, Stop> {
    let Some(copy) = state.copy.as_ref().filter(|c| c.is_whole() && c.mac == chip.mac) else { return Ok(None) };
    let stored = copy.is_stored;
    let io = chip.rom.io().clone();
    // Begun here, and no HandOS has run since that could have stored something.
    if state.begun == Some(chip.mac) && !matches!(look.found, Found::HandOs { .. } | Found::Trial { .. }) {
        return Ok(Some(Copy { whole: true, fresh: true, stored }));
    }
    // Begun before this page was opened: there is nothing on the device that starts, nor anything of an owner's.
    let is_empty = match look.found {
        Found::Nothing => true,
        Found::Unsure => chip.is_blank(STORES).await?,
        _ => false,
    };
    if copy.is_file && is_empty {
        return Ok(Some(Copy { whole: true, fresh: true, stored }));
    }
    io.begin(Stage::Compare, u64::from(FLASH));
    for (i, block) in copy.data[..FLASH as usize].chunks(BLOCK as usize).enumerate() {
        if !chip.holds(i as u32 * BLOCK, block).await? {
            return Ok(Some(Copy { whole: true, fresh: false, stored }));
        }
        io.more(u64::from(BLOCK));
    }
    Ok(Some(Copy { whole: true, fresh: true, stored }))
}
